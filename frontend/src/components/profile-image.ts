import type { Area } from "react-easy-crop";

export async function jpegBase64(file:File, crop?: Area){
  if(file.size>30*1024*1024) throw new Error("Choose an image smaller than 30 MB");
  const bitmap = await createImageBitmap(file);
  try {
    const source = crop ?? { x: 0, y: 0, width: bitmap.width, height: bitmap.height };
    const ratio = Math.min(1, 1024 / Math.max(source.width, source.height));
    const canvas = document.createElement("canvas");
    // WhatsApp's own profile pictures use a square 640px JPEG.
    canvas.width = crop ? 640 : Math.max(1, Math.round(source.width * ratio));
    canvas.height = crop ? 640 : Math.max(1, Math.round(source.height * ratio));
    const context = canvas.getContext("2d");
    if (!context) throw new Error("Image conversion unavailable");
    context.fillStyle = "#fff";
    context.fillRect(0, 0, canvas.width, canvas.height);
    context.imageSmoothingQuality = "high";
    context.drawImage(bitmap, source.x, source.y, source.width, source.height, 0, 0, canvas.width, canvas.height);
    return canvas.toDataURL("image/jpeg", 0.87).split(",")[1];
  } finally {
    bitmap.close();
  }
}
