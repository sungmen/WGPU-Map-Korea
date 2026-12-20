// Korean local time drives the palette, regardless of the viewer's time zone.
const stops=[
  [0, '#091426', '#27354f'],
  [5, '#091426', '#27354f'],
  [6.5, '#748db9', '#efc3a0'],
  [8, '#438fe0', '#c8e4fa'],
  [16, '#438fe0', '#c8e4fa'],
  [18, '#596aab', '#e6aa91'],
  [20, '#091426', '#27354f'],
  [24, '#091426', '#27354f']
];
export function koreaHour(date=new Date()) {
  return (date.getUTCHours()+9+date.getUTCMinutes()/60+date.getUTCSeconds()/3600)%24;
}
function blendColor(from,to,t) {
  const a=parseInt(from.slice(1),16),b=parseInt(to.slice(1),16);
  const rgb=[16,8,0].map(shift=>Math.round(((a>>shift)&255)*(1-t)+((b>>shift)&255)*t));
  return '#'+rgb.map(value=>value.toString(16).padStart(2,'0')).join('');
}
export function skyAt(date=new Date()) {
  const hour=koreaHour(date);
  const end=stops.findIndex(stop=>stop[0]>hour),from=stops[end-1],to=stops[end];
  const progress=(hour-from[0])/(to[0]-from[0]);
  const t=progress*progress*(3-2*progress);
  return {
    'sky-color':blendColor(from[1],to[1],t),
    'horizon-color':blendColor(from[2],to[2],t),
    'sky-horizon-blend':.65,
    'horizon-fog-blend':0,
    'atmosphere-blend':0
  };
}
