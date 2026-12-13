import {
  ConnectionState,
  createLocalVideoTrack,
  LocalVideoTrack,
  Room,
  RoomEvent,
  Track,
  type VideoCaptureOptions,
  VideoPresets,
} from "livekit-client";
import { errorMessage } from "./errors.js";
import type { CameraSessionEvent } from "./phone-camera-machine.js";
import { type PhoneStartStage, phoneStartError } from "./phone-errors.js";
import {
  applyZoom,
  availableCameras,
  type CameraOption,
  currentZoom,
  type ZoomRange,
  zoomRange,
} from "./phone-lenses.js";
import {
  type CameraOrientation,
  orientedFrameSize,
} from "./phone-orientation.js";
import type { ClaimRoomConnection, RoomConnection } from "./room-connection.js";

const PHONE_CAMERA_FRAME_RATE = 15;
const CHOSEN_CAMERA_KEY = "phone-camera-lens";

export type VideoOrientation = CameraOrientation | "automatic";
export type VideoFlow = "waiting" | "sending" | "stalled";
export type CameraControls = {
  cameras: CameraOption[];
  activeCameraId?: string;
  zoom: { range: ZoomRange; value: number } | null;
};

type SessionOptions = {
  connection: RoomConnection;
  claimRoomConnection: ClaimRoomConnection;
  preview: HTMLVideoElement | null;
  orientation: VideoOrientation;
  isFlipped: () => boolean;
  send: (event: CameraSessionEvent) => void;
  onStatus: (message: string) => void;
  onControls: (controls: CameraControls) => void;
  onVideoFlow: (flow: VideoFlow) => void;
};

function captureOptions(
  deviceId?: VideoCaptureOptions["deviceId"],
): VideoCaptureOptions {
  return {
    ...(deviceId ? { deviceId } : { facingMode: "environment" }),
    resolution: {
      ...VideoPresets.h720.resolution,
      frameRate: PHONE_CAMERA_FRAME_RATE,
    },
  };
}

function rememberedCamera(): string | undefined {
  try {
    return localStorage.getItem(CHOSEN_CAMERA_KEY) ?? undefined;
  } catch {
    return undefined;
  }
}

function rememberCamera(deviceId: string): void {
  try {
    localStorage.setItem(CHOSEN_CAMERA_KEY, deviceId);
  } catch {
    // Streaming works even when browser storage is unavailable.
  }
}

async function createOrientedOutput(
  cameraTrack: LocalVideoTrack,
  orientation: CameraOrientation,
  isFlipped: () => boolean,
): Promise<{
  track: LocalVideoTrack;
  stop: () => void;
  refresh: () => Promise<void>;
}> {
  const source = document.createElement("video");
  source.muted = true;
  source.playsInline = true;
  // Not cameraTrack.attach(): on Safari and Firefox it reassigns srcObject in a
  // timeout, which aborts the play() awaited below.
  source.srcObject = new MediaStream([cameraTrack.mediaStreamTrack]);
  const canvas = document.createElement("canvas");
  const context = canvas.getContext("2d");
  if (!context || typeof canvas.captureStream !== "function") {
    source.srcObject = null;
    throw new Error("This browser does not support rotating the camera stream");
  }
  let canvasTrack: MediaStreamTrack | undefined;
  let animationFrame = 0;
  let lastFrameTime = 0;
  const drawFrame = (time: number): void => {
    if (
      source.videoWidth &&
      source.videoHeight &&
      time - lastFrameTime >= 1000 / PHONE_CAMERA_FRAME_RATE
    ) {
      const frame = orientedFrameSize(
        source.videoWidth,
        source.videoHeight,
        orientation,
      );
      if (canvas.width !== frame.width || canvas.height !== frame.height) {
        canvas.width = frame.width;
        canvas.height = frame.height;
      }
      context.save();
      if ((orientation === "landscape") !== isFlipped()) {
        context.translate(canvas.width, canvas.height);
        context.rotate(Math.PI);
      }
      if (frame.rotate) {
        context.translate(canvas.width, 0);
        context.rotate(Math.PI / 2);
      }
      context.drawImage(source, 0, 0, source.videoWidth, source.videoHeight);
      context.restore();
      lastFrameTime = time;
    }
    animationFrame = requestAnimationFrame(drawFrame);
  };
  try {
    await source.play();
    const initialFrame = orientedFrameSize(
      source.videoWidth || 1280,
      source.videoHeight || 720,
      orientation,
    );
    canvas.width = initialFrame.width;
    canvas.height = initialFrame.height;
    canvasTrack = canvas
      .captureStream(PHONE_CAMERA_FRAME_RATE)
      .getVideoTracks()[0];
    if (!canvasTrack)
      throw new Error("Could not create the rotated camera stream");
    const track = new LocalVideoTrack(canvasTrack, undefined, true);
    animationFrame = requestAnimationFrame(drawFrame);
    return {
      track,
      refresh: async () => {
        source.srcObject = new MediaStream([cameraTrack.mediaStreamTrack]);
        await source.play();
      },
      stop: () => {
        cancelAnimationFrame(animationFrame);
        track.stop();
        source.srcObject = null;
      },
    };
  } catch (error) {
    canvasTrack?.stop();
    source.srcObject = null;
    throw error;
  }
}

/** Owns all resources for one attempt, from camera permission through disconnect. */
export function startCameraSession({
  connection,
  claimRoomConnection,
  preview,
  orientation,
  isFlipped,
  send,
  onStatus,
  onControls,
  onVideoFlow,
}: SessionOptions) {
  const releaseConnection = claimRoomConnection(connection);
  if (!releaseConnection) {
    onStatus(
      "Leave the room in Room viewer or use a separate viewer token in Setup.",
    );
    send({ type: "FAIL" });
    return null;
  }

  const lifetime = new AbortController();
  const { signal } = lifetime;
  let room: Room | undefined;
  let camera: LocalVideoTrack | undefined;
  let output: Awaited<ReturnType<typeof createOrientedOutput>> | undefined;
  let wakeLock: WakeLockSentinel | undefined;
  let controls: CameraControls | undefined;
  let sampleTimer: ReturnType<typeof setTimeout> | undefined;

  function stop(): void {
    if (signal.aborted) return;
    lifetime.abort();
    clearTimeout(sampleTimer);
    void wakeLock?.release().catch(() => {});
    room
      ?.off(RoomEvent.Reconnecting, reconnecting)
      .off(RoomEvent.Reconnected, connected)
      .off(RoomEvent.Disconnected, disconnected);
    if (preview) (output?.track ?? camera)?.detach(preview);
    output?.stop();
    camera?.stop();
    // Keep the participant reserved until the old room has finished leaving.
    const leaving = room?.disconnect(false) ?? Promise.resolve();
    void leaving.catch(() => {}).finally(releaseConnection);
  }

  async function keepScreenAwake(): Promise<void> {
    if (wakeLock || !("wakeLock" in navigator)) return;
    try {
      const lock = await navigator.wakeLock.request("screen");
      if (signal.aborted || wakeLock) {
        await lock.release();
        return;
      }
      wakeLock = lock;
      lock.addEventListener(
        "release",
        () => {
          if (wakeLock === lock) wakeLock = undefined;
        },
        { once: true },
      );
    } catch {
      // Streaming still works without a wake lock.
    }
  }

  async function updateControls(track: LocalVideoTrack): Promise<void> {
    const cameras = await availableCameras().catch(() => []);
    if (signal.aborted) return;
    const device = track.mediaStreamTrack;
    const range = zoomRange(device);
    controls = {
      cameras,
      activeCameraId: device.getSettings().deviceId,
      zoom: range ? { range, value: currentZoom(device) ?? range.min } : null,
    };
    onControls(controls);
  }

  async function changeZoom(value: number): Promise<void> {
    if (!camera || !controls?.zoom || signal.aborted) return;
    const updated = { ...controls, zoom: { ...controls.zoom, value } };
    controls = updated;
    onControls(updated);
    try {
      await applyZoom(camera.mediaStreamTrack, value);
    } catch {
      if (signal.aborted || controls !== updated) return;
      controls = { ...updated, zoom: null };
      onControls(controls);
    }
  }

  async function restartCamera(deviceId?: string): Promise<void> {
    if (!camera || signal.aborted) return;
    try {
      await camera.restartTrack(
        deviceId ? captureOptions({ exact: deviceId }) : undefined,
      );
      if (signal.aborted) {
        camera.stop();
        return;
      }
      await output?.refresh();
      if (signal.aborted) return;
      if (deviceId) rememberCamera(deviceId);
    } catch (error: unknown) {
      if (signal.aborted) return;
      const action = deviceId ? "switch" : "restart";
      onStatus(
        `Could not ${action} camera: ${errorMessage(error, "unknown error")}`,
      );
    }
    await updateControls(camera);
  }

  function reconnecting(): void {
    onStatus("Reconnecting…");
  }

  function connected(): void {
    onStatus("Connected to the room.");
  }

  function disconnected(): void {
    if (signal.aborted) return;
    onStatus("Disconnected. Tap Start streaming to try again.");
    send({ type: "FAIL" });
  }

  function resume(): void {
    if (document.hidden) return;
    if (room?.state === ConnectionState.Disconnected) {
      disconnected();
      return;
    }
    void keepScreenAwake();
    if (camera?.mediaStreamTrack.readyState === "ended") void restartCamera();
  }

  function monitorVideo(track: LocalVideoTrack): void {
    let previousFrames = 0;
    let lastProgress = performance.now();
    async function sample(): Promise<void> {
      const report = await track.getRTCStatsReport().catch(() => undefined);
      if (signal.aborted) return;
      let frames = 0;
      report?.forEach((entry) => {
        if (
          entry.type === "outbound-rtp" &&
          typeof entry.framesSent === "number"
        ) {
          frames += entry.framesSent;
        }
      });
      const now = performance.now();
      if (frames > previousFrames) {
        lastProgress = now;
        onVideoFlow("sending");
      } else if (now - lastProgress >= 4000) {
        onVideoFlow("stalled");
      }
      previousFrames = frames;
      sampleTimer = setTimeout(() => void sample(), 1000);
    }
    void sample();
  }

  async function publish(): Promise<void> {
    let stage: PhoneStartStage = "camera";
    try {
      onStatus("Connecting…");
      onVideoFlow("waiting");
      const preferredCameraId = rememberedCamera();
      camera = await createLocalVideoTrack(
        captureOptions(
          preferredCameraId ? { ideal: preferredCameraId } : undefined,
        ),
      );
      // Camera permission and canvas startup can resolve after the session exits.
      if (signal.aborted) {
        camera.stop();
        return;
      }
      send({ type: "CAPTURED" });
      stage = "prepare";
      if (orientation !== "automatic") {
        output = await createOrientedOutput(camera, orientation, isFlipped);
        if (signal.aborted) {
          output.stop();
          return;
        }
      }
      // Automatic orientation keeps publishing while canvas animation is suspended.
      const publishedTrack = output?.track ?? camera;
      if (preview) publishedTrack.attach(preview);
      send({ type: "PREPARED" });
      stage = "connect";
      room = new Room({ adaptiveStream: false, dynacast: false });
      await room.connect(connection.serverUrl, connection.token.value);
      if (signal.aborted) return;
      send({ type: "CONNECTED" });
      stage = "publish";
      await room.localParticipant.publishTrack(publishedTrack, {
        source: Track.Source.Camera,
        simulcast: false,
        videoEncoding: {
          ...VideoPresets.h720.encoding,
          maxFramerate: PHONE_CAMERA_FRAME_RATE,
        },
      });
      if (signal.aborted) return;
      room
        .on(RoomEvent.Reconnecting, reconnecting)
        .on(RoomEvent.Reconnected, connected)
        .on(RoomEvent.Disconnected, disconnected);
      document.addEventListener("visibilitychange", resume, { signal });
      send({ type: "PUBLISHED" });
      connected();
      void keepScreenAwake();
      monitorVideo(publishedTrack);
      await updateControls(camera);
    } catch (error: unknown) {
      if (signal.aborted) return;
      onStatus(phoneStartError(error, stage, connection.token.expiresAt));
      send({ type: "FAIL" });
    }
  }

  void publish();
  return { stop, switchCamera: restartCamera, changeZoom };
}
