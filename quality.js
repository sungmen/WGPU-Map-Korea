export const QUALITY_PRESETS=Object.freeze({
  economy:Object.freeze({label:'절약',scale:.65,samples:1}),
  balanced:Object.freeze({label:'균형',scale:.85,samples:4}),
  sharp:Object.freeze({label:'선명',scale:1,samples:4})
});

// All render attachments and the canvas must use the same physical size.
export function qualityDimensions(width,height,scale,limit=8192) {
  if(![width,height,scale,limit].every(Number.isFinite)||width<0||height<0||scale<=0||scale>1||limit<1)throw new Error('Invalid rendering dimensions');
  const desiredWidth=Math.max(1,width*scale),desiredHeight=Math.max(1,height*scale);
  const ratio=Math.min(1,Math.floor(limit)/desiredWidth,Math.floor(limit)/desiredHeight);
  return {width:Math.max(1,Math.min(Math.floor(limit),Math.round(desiredWidth*ratio))),height:Math.max(1,Math.min(Math.floor(limit),Math.round(desiredHeight*ratio)))};
}
