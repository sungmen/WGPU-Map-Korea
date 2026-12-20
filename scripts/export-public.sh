#!/usr/bin/env bash
# Builds a fresh public repository without this repository's history.
#
#   bash scripts/export-public.sh <new-empty-dir> "<name>" "<id+login@users.noreply.github.com>"
#
# main: the committed source at HEAD (`git archive`, honouring export-ignore).
# site: the packaged out/ directory that the Pages workflow publishes.
# Both commits use only the given name and noreply address. The script stops
# if either branch contains a home-directory path or this checkout's email.
set -euo pipefail

if [[ $# -ne 3 ]]; then
  echo "usage: $0 <new-empty-dir> <name> <noreply-email>" >&2
  exit 2
fi
dest=$1 name=$2 email=$3
root=$(git rev-parse --show-toplevel)

if [[ $email != *@users.noreply.github.com && $email != *@example.invalid ]]; then
  echo "Use a GitHub noreply address (…@users.noreply.github.com)." >&2
  exit 2
fi
if [[ -e $dest && -n $(ls -A "$dest") ]]; then
  echo "$dest is not empty." >&2
  exit 2
fi
if [[ -n $(git -C "$root" status --porcelain --untracked-files=no) ]]; then
  echo "Commit or stash tracked changes first; only HEAD is exported." >&2
  exit 2
fi
if [[ ! -f $root/out/beta_3/index.html || ! -f $root/out/.nojekyll ]]; then
  echo "Package the site into out/ first (scripts/package-national.py)." >&2
  exit 2
fi

mkdir -p "$dest"
dest=$(cd "$dest" && pwd)
source_commit=$(git -C "$root" rev-parse --short HEAD)
git -C "$root" archive --format=tar HEAD | tar -x -C "$dest"

export GIT_AUTHOR_NAME=$name GIT_AUTHOR_EMAIL=$email GIT_COMMITTER_NAME=$name GIT_COMMITTER_EMAIL=$email
git -C "$dest" init -q -b main
git -C "$dest" config core.hooksPath /dev/null
git -C "$dest" add -A
git -C "$dest" commit -q -m "chore: 대한민국 입체지도 공개 소스" -m "개발 저장소 ${source_commit}의 git archive 내보내기"

git -C "$dest" checkout -q --orphan site
git -C "$dest" rm -rq --cached .
git -C "$dest" clean -fdqx
(cd "$root/out" && tar -cf - .) | tar -x -C "$dest"
git -C "$dest" add -A
git -C "$dest" commit -q -m "chore(site): 정적 사이트 게시본" -m "개발 저장소 ${source_commit}에서 패키징한 out/"
git -C "$dest" checkout -q main

# Personal-information check over both branches, binary files included. This
# script names the patterns it looks for, so it is left out of the scan.
leaks=0
scan=(main site -- . ':!scripts/export-public.sh')
for pattern in "/Users/" "/home/" "$HOME"; do
  if git -C "$dest" grep -q -a -F -e "$pattern" "${scan[@]}" 2>/dev/null; then
    echo "Found \"$pattern\" in:" >&2
    git -C "$dest" grep -l -a -F -e "$pattern" "${scan[@]}" >&2
    leaks=1
  fi
done
own_email=$(git -C "$root" config user.email || true)
# A checkout that already commits as the noreply address has nothing to hide.
[[ $own_email == "$email" ]] && own_email=
if [[ -n $own_email ]] && git -C "$dest" grep -q -a -F -e "$own_email" "${scan[@]}"; then
  echo "This checkout's git email appears in the export." >&2
  leaks=1
fi
if [[ -n $own_email ]] && git -C "$dest" log --all --format='%ae%n%ce' | grep -q -F -e "$own_email"; then
  echo "This checkout's git email is a commit author." >&2
  leaks=1
fi
if [[ $leaks -ne 0 ]]; then
  echo "Export stopped at $dest; nothing was pushed." >&2
  exit 1
fi

echo "Exported $source_commit to $dest (branches main and site)."
echo "Next: create an empty GitHub repository, then"
echo "  git -C \"$dest\" remote add origin <repository URL>"
echo "  git -C \"$dest\" push -u origin main site"
echo "and set Settings → Pages → Source to \"GitHub Actions\"."
