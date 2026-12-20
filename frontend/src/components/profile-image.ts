export async function jpegBase64(file:File){
  if(file.size>30*1024*1024) throw new Error("Choose an image smaller than 30 MB");
  const bitmap=await createImageBitmap(file);const ratio=Math.min(1,1024/Math.max(bitmap.width,bitmap.height));
  const canvas=document.createElement("canvas");canvas.width=Math.max(1,Math.round(bitmap.width*ratio));canvas.height=Math.max(1,Math.round(bitmap.height*ratio));
  const context=canvas.getContext("2d");if(!context){bitmap.close();throw new Error("Image conversion unavailable");}
  context.fillStyle="#fff";context.fillRect(0,0,canvas.width,canvas.height);context.drawImage(bitmap,0,0,canvas.width,canvas.height);bitmap.close();
  return canvas.toDataURL("image/jpeg",0.87).split(",")[1];
}
