export type CameraOption = { deviceId: string; name: string };

const BACK_LENS_LABELS = [
  { pattern: /^back ultra wide camera$/i, name: "0.5×" },
  { pattern: /^back camera$/i, name: "1×" },
  { pattern: /^back telephoto camera$/i, name: "Tele" },
];

// Browsers expose camera labels after granting capture permission.
export async function availableCameras(): Promise<CameraOption[]> {
  const devices = await navigator.mediaDevices.enumerateDevices();
  return devices
    .filter((device) => device.kind === "videoinput" && device.deviceId)
    .map((device, index) => {
      const lensLabel = BACK_LENS_LABELS.find(({ pattern }) =>
        pattern.test(device.label),
      );
      return {
        deviceId: device.deviceId,
        name: lensLabel?.name ?? (device.label || `Camera ${index + 1}`),
      };
    });
}

export type ZoomRange = { min: number; max: number; step: number };

// Zoom is not yet in TypeScript's DOM types.
type ZoomCapabilities = {
  zoom?: { min?: number; max?: number; step?: number };
};
type ZoomSettings = { zoom?: number };

export function zoomRange(track: MediaStreamTrack): ZoomRange | null {
  if (typeof track.getCapabilities !== "function") return null;
  const { zoom } = track.getCapabilities() as ZoomCapabilities;
  if (zoom?.min === undefined || zoom.max === undefined) return null;
  if (zoom.max <= zoom.min) return null;
  return { min: zoom.min, max: zoom.max, step: zoom.step || 0.1 };
}

export function currentZoom(track: MediaStreamTrack): number | null {
  return (track.getSettings() as ZoomSettings).zoom ?? null;
}

export async function applyZoom(
  track: MediaStreamTrack,
  zoom: number,
): Promise<void> {
  await track.applyConstraints({
    advanced: [{ zoom } as MediaTrackConstraintSet],
  });
}
