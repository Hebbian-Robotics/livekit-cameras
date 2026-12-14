export const cameraRotations = ["automatic", "0", "90", "180", "270"] as const;
export type VideoOrientation = (typeof cameraRotations)[number];
export type CameraRotation = Exclude<VideoOrientation, "automatic">;

export function orientedFrameSize(
  width: number,
  height: number,
  rotation: CameraRotation,
): { width: number; height: number } {
  return rotation === "90" || rotation === "270"
    ? { width: height, height: width }
    : { width, height };
}
