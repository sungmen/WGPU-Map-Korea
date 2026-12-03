#!/usr/bin/env bash
set -euo pipefail

root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)
image='ghcr.io/project-osrm/osrm-backend:26.10.0-debian@sha256:55dbfd47d984c2cacd64e32901b4321c86b5ec761438e69aa053dc78698a786f'
source_path="$root/../data/south-korea/raw/osm/south-korea-261009.osm.pbf"
source_sha256='70007aa979f8e362ca609fdc2d6302164c2f1379f11c8fc5fd39a7a2e79d3c17'
graph_id='korea-261009-car-osrm-26.10.0'
routing_dir="$root/.local-data/routing"
graph="$routing_dir/$graph_id"
lock_dir="$routing_dir/.$graph_id.lock"
container='wgpumap-local-osrm'
endpoint='http://127.0.0.1:15000'

die() { printf '%s\n' "$*" >&2; exit 1; }
graph_ready() {
    [[ -f "$graph/.ready" && $(<"$graph/.ready") == "$source_sha256" &&
        -s "$graph/korea.osrm.partition" && -s "$graph/korea.osrm.cell_metrics" ]]
}

prepare() (
    if graph_ready; then
        printf 'Graph already prepared at %s\n' "$graph"
        return
    fi
    mkdir -p -- "$routing_dir"
    mkdir -- "$lock_dir" 2>/dev/null || die "Another preparation holds $lock_dir"
    staging=''
    trap '[[ -z "$staging" ]] || rm -rf -- "$staging" || true; rmdir -- "$lock_dir"' EXIT
    if graph_ready; then
        printf 'Graph already prepared at %s\n' "$graph"
        return
    fi
    [[ ! -e "$graph" ]] || die "Incomplete graph at $graph; inspect it before preparing again."
    [[ -f "$source_path" ]] || die "OSM input is missing at $source_path"
    printf '%s  %s\n' "$source_sha256" "$source_path" | shasum -a 256 -c -

    docker image inspect "$image" >/dev/null 2>&1 || docker pull "$image"
    staging=$(mktemp -d "$routing_dir/.$graph_id.partial.XXXXXX")
    printf 'Preparing graph in %s\n' "$staging"
    local tools=(docker run --rm --pull=never --network none --user "$(id -u):$(id -g)"
        --mount "type=bind,source=$source_path,target=/input/source.osm.pbf,readonly"
        --mount "type=bind,source=$staging,target=/data" "$image")
    "${tools[@]}" osrm-extract /input/source.osm.pbf --profile /opt/car.lua --output /data/korea --threads 4
    "${tools[@]}" osrm-partition /data/korea.osrm --threads 4
    "${tools[@]}" osrm-customize /data/korea.osrm --threads 4
    "${tools[@]}" osrm-routed /data/korea.osrm --algorithm mld --mmap --threads 2 --trial
    printf '%s\n' "$source_sha256" > "$staging/.ready"
    mv -- "$staging" "$graph"
    staging=''
    printf 'Graph ready at %s\n' "$graph"
)

owned_container() {
    [[ $(docker container inspect --format '{{ index .Config.Labels "io.wgpumap.routing" }}' "$container" 2>/dev/null) == "$graph_id" ]]
}

serve() {
    graph_ready || die "Run $0 prepare first."
    if docker container inspect "$container" >/dev/null 2>&1; then
        owned_container || die "A different container already uses the name $container."
        [[ $(docker container inspect --format '{{.State.Running}}' "$container") == true ]] ||
            die "Container $container exists but is not running."
    else
        docker run --detach --rm --pull=never --name "$container" --label "io.wgpumap.routing=$graph_id" \
            --publish 127.0.0.1:15000:5000 --read-only --user "$(id -u):$(id -g)" \
            --mount "type=bind,source=$graph,target=/data,readonly" "$image" \
            osrm-routed /data/korea.osrm --algorithm mld --mmap --threads 2 --max-viaroute-size 24 > /dev/null
    fi
    printf 'Local driving route endpoint %s/route/v1/driving/\n' "$endpoint"
}

case "${1:-}" in
    prepare) prepare ;;
    serve) serve ;;
    status)
        if graph_ready; then printf 'Graph ready at %s\n' "$graph"; else printf 'Graph not prepared\n'; fi
        if owned_container; then
            docker container inspect --format 'Route service {{.State.Status}}' "$container"
            printf '%s/route/v1/driving/\n' "$endpoint"
        else
            printf 'Local route service stopped\n'
        fi
        ;;
    *) die "Usage: $0 {prepare|serve|status}" ;;
esac
