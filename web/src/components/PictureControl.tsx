import { useRef, useState } from 'react';
import { api } from '../api/client';
import type { ImageInfo, ParamSpec } from '../api/types';
import { decodePicture } from '../lib/decodePicture';
import { formatBytes, nameFromFile, uniqueName } from '../lib/pictures';
import { describeError, useToast } from '../state/toasts';

/**
 * Chooses the picture the picture effect shows, and uploads new ones. The browser reads the file
 * and shrinks it, and sends the pixels; nothing leaves your computer.
 */
export function PictureControl({
  spec,
  value,
  images,
  onChange,
}: {
  spec: Extract<ParamSpec, { type: 'image' }>;
  value: string;
  images: ImageInfo[];
  onChange: (name: string) => void;
}) {
  const toast = useToast();
  const input = useRef<HTMLInputElement>(null);
  const [busy, setBusy] = useState(false);
  const [sure, setSure] = useState(false);
  const chosen = images.find((i) => i.name === value);

  const upload = async (file: File) => {
    setBusy(true);
    try {
      const picture = await decodePicture(file);
      const name = uniqueName(nameFromFile(file.name), images.map((i) => i.name));
      await api.putImage(name, picture, picture.rgb);
      onChange(name);
      if (picture.firstFrameOnly) toast('This browser can only read the first frame of a GIF, so an animated one will not move.');
    } catch (e) {
      toast(describeError(e));
    } finally {
      setBusy(false);
      if (input.current) input.current.value = '';
    }
  };

  const remove = async () => {
    if (!sure) {
      setSure(true);
      setTimeout(() => setSure(false), 3000);
      return;
    }
    setSure(false);
    try {
      await api.deleteImage(value);
    } catch (e) {
      toast(describeError(e));
    }
  };

  const selectId = `picture-${spec.property}`;
  return (
    <div className="grid gap-2" title={spec.tooltip}>
      <label htmlFor={selectId} className="text-muted">
        {spec.label}
      </label>
      <select id={selectId} className="field" value={value} onChange={(e) => onChange(e.currentTarget.value)}>
        <option value="">{images.length === 0 ? 'No pictures yet' : 'Choose a picture'}</option>
        {value !== '' && !chosen && <option value={value}>{value} (not uploaded)</option>}
        {images.map((i) => (
          <option key={i.name} value={i.name}>
            {i.name}
          </option>
        ))}
      </select>
      {chosen && (
        <p className="text-meta text-muted">
          {chosen.width} × {chosen.height}
          {chosen.frames > 1 ? `, ${chosen.frames} frames` : ''}, {formatBytes(chosen.bytes)}
        </p>
      )}
      <div className="flex flex-wrap gap-2">
        <input
          ref={input}
          type="file"
          accept="image/*"
          hidden
          aria-label="Choose a picture file to upload"
          onChange={(e) => {
            const file = e.currentTarget.files?.[0];
            if (file) void upload(file);
          }}
        />
        <button type="button" className="btn" disabled={busy} onClick={() => input.current?.click()}>
          {busy ? 'Reading the picture…' : 'Upload a picture'}
        </button>
        {chosen && (
          <button type="button" className="btn btn-quiet" onClick={() => void remove()}>
            {sure ? 'Really delete it?' : 'Delete'}
          </button>
        )}
      </div>
    </div>
  );
}
