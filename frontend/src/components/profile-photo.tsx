import { useEffect, useState } from "react";
import Cropper, { type Area } from "react-easy-crop";
import { RotateCcw, Upload } from "lucide-react";
import { ErrorNote } from "@/components/common";
import { jpegBase64 } from "@/components/profile-image";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Field, FieldLabel } from "@/components/ui/field";

type Props = {
  file: File;
  onCancel: () => void;
  onUpload: (jpeg: string) => Promise<boolean>;
  error: string;
};

export function ProfilePhotoEditor({ file, onCancel, onUpload, error }: Props) {
  const [source, setSource] = useState("");
  const [crop, setCrop] = useState({ x: 0, y: 0 });
  const [zoom, setZoom] = useState(1);
  const [area, setArea] = useState<Area>();
  const [busy, setBusy] = useState(false);
  const [imageError, setImageError] = useState("");

  useEffect(() => {
    const url = URL.createObjectURL(file);
    setSource(url);
    return () => URL.revokeObjectURL(url);
  }, [file]);

  async function upload() {
    if (!area || busy) return;
    setBusy(true);
    setImageError("");
    try {
      const jpeg = await jpegBase64(file, area);
      if (await onUpload(jpeg)) onCancel();
    } catch {
      setImageError("The image could not be converted. Choose a JPEG, PNG or WebP image.");
    } finally {
      setBusy(false);
    }
  }

  return <Dialog open onOpenChange={open => { if (!open && !busy) onCancel(); }}>
    <DialogContent className="max-h-[95dvh] overflow-y-auto sm:max-w-md" showCloseButton={!busy}>
      <DialogHeader>
        <DialogTitle>Crop profile photo</DialogTitle>
        <DialogDescription>Drag to position the photo. The circle shows how it will appear in WhatsApp.</DialogDescription>
      </DialogHeader>
      <div className="relative h-[min(44dvh,340px)] overflow-hidden rounded-lg bg-neutral-900">
        {source && <Cropper
          image={source}
          crop={crop}
          zoom={zoom}
          aspect={1}
          cropShape="round"
          showGrid={false}
          minZoom={1}
          maxZoom={4}
          onCropChange={setCrop}
          onZoomChange={setZoom}
          onCropComplete={(_, pixels) => setArea(pixels)}
          mediaProps={{
            alt: "Profile photo preview",
            onError: () => setImageError("Cannot open this image. Choose a JPEG, PNG or WebP image."),
          }}
        />}
      </div>
      <Field>
        <FieldLabel htmlFor="profile-zoom">Zoom</FieldLabel>
        <div className="flex items-center gap-3">
          <input id="profile-zoom" className="min-w-0 flex-1 accent-primary" type="range" min={1} max={4}
            step={0.01} value={zoom} onChange={e => setZoom(e.target.valueAsNumber)} disabled={busy}/>
          <Button type="button" variant="outline" size="sm" disabled={busy} onClick={() => {
            setCrop({ x: 0, y: 0 });
            setZoom(1);
          }}><RotateCcw/> Reset</Button>
        </div>
      </Field>
      <ErrorNote message={imageError || error}/>
      <DialogFooter>
        <Button type="button" variant="outline" disabled={busy} onClick={onCancel}>Cancel</Button>
        <Button type="button" disabled={!area || busy} onClick={() => void upload()}>
          <Upload/> {busy ? "Uploading…" : "Upload photo"}
        </Button>
      </DialogFooter>
    </DialogContent>
  </Dialog>;
}
