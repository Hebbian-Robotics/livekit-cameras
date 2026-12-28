import { useMachine } from "@xstate/react";
import { RotateCwIcon } from "lucide-react";
import { useRef, useState } from "react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuIconTrigger,
  DropdownMenuRadioGroup,
  DropdownMenuRadioItem,
} from "@/components/ui/dropdown-menu";
import {
  Field,
  FieldLabel,
  FieldLegend,
  FieldSet,
  FieldTitle,
} from "@/components/ui/field";
import {
  NativeSelect,
  NativeSelectOption,
} from "@/components/ui/native-select";
import { Slider } from "@/components/ui/slider";
import { phoneCameraMachine } from "./phone-camera-machine.js";
import {
  type CameraControls,
  startCameraSession,
  type VideoFlow,
} from "./phone-camera-session.js";
import { cameraRotations, type VideoOrientation } from "./phone-orientation.js";
import type { ClaimRoomConnection, RoomConnection } from "./room-connection.js";
import "./phone.css";

export function PhoneCamera({
  connection,
  claimRoomConnection,
}: {
  connection: RoomConnection;
  claimRoomConnection: ClaimRoomConnection;
}) {
  const [status, setStatus] = useState("Ready to stream.");
  const [orientation, setOrientation] = useState<VideoOrientation>("automatic");
  const [videoFlow, setVideoFlow] = useState<VideoFlow>("waiting");
  const orientationRef = useRef<VideoOrientation>("automatic");
  const [rotating, setRotating] = useState(false);
  const preview = useRef<HTMLVideoElement>(null);
  const [controls, setControls] = useState<CameraControls | null>(null);
  const session = useRef<ReturnType<typeof startCameraSession>>(null);
  const [cameraSnapshot, sendCameraEvent] = useMachine(phoneCameraMachine, {
    input: {
      start: (send) => {
        const current = startCameraSession({
          connection,
          claimRoomConnection,
          preview: preview.current,
          orientation: orientationRef.current,
          send,
          onStatus: setStatus,
          onControls: setControls,
          onVideoFlow: setVideoFlow,
        });
        session.current = current;
        return () => {
          current?.stop();
          session.current = null;
          setControls(null);
        };
      },
    },
  });
  const cameraState = cameraSnapshot.matches({ active: "starting" })
    ? "starting"
    : cameraSnapshot.matches({ active: "streaming" })
      ? "streaming"
      : "idle";
  const { cameras = [], activeCameraId, zoom } = controls ?? {};

  const orientationLabel =
    orientation === "automatic" ? "Automatic" : `${orientation}°`;

  async function changeOrientation(value: unknown): Promise<void> {
    const next = cameraRotations.find((rotation) => rotation === value);
    if (next === undefined || rotating) return;
    setRotating(true);
    try {
      await session.current?.rotateCamera(next);
      orientationRef.current = next;
      setOrientation(next);
    } catch (error) {
      setStatus(
        error instanceof Error ? error.message : "Could not rotate the camera.",
      );
    } finally {
      setRotating(false);
    }
  }

  return (
    <section className="phone-camera">
      <header className="phone-header">
        <h1>Browser camera</h1>
        <Badge
          variant="secondary"
          className={`connection-badge ${cameraState === "streaming" && videoFlow === "sending" ? "is-live" : ""}`}
        >
          {cameraState === "streaming"
            ? videoFlow === "sending"
              ? "Live"
              : videoFlow === "stalled"
                ? "Video stalled"
                : "Waiting for video"
            : cameraState === "starting"
              ? "Connecting"
              : "Offline"}
        </Badge>
      </header>
      <p className="phone-intro">
        Place your device where you need a camera. Keep this page open while
        streaming.
      </p>
      <p className="camera-name">Camera: {connection.token.identity}</p>
      <div
        className={`picture ${cameraState === "streaming" ? "is-live" : ""}`}
      >
        <video
          ref={preview}
          autoPlay
          muted
          playsInline
          aria-label="Camera preview"
        />
        {cameraState !== "streaming" && (
          <p className="preview-placeholder">Camera preview</p>
        )}
      </div>
      <FieldSet className="gap-2">
        <FieldLegend variant="label">Video orientation</FieldLegend>
        <div className="flex items-center gap-2">
          <DropdownMenu modal={false}>
            <DropdownMenuIconTrigger
              label={`Rotate camera: ${orientationLabel}`}
              tooltip="Rotate camera"
              variant="outline"
              disabled={cameraState === "starting" || rotating}
            >
              <RotateCwIcon aria-hidden="true" />
            </DropdownMenuIconTrigger>
            <DropdownMenuContent className="min-w-42" collisionPadding={12}>
              <DropdownMenuRadioGroup
                aria-label="Rotate camera"
                value={orientation}
                onValueChange={(value) => void changeOrientation(value)}
              >
                {cameraRotations.map((angle) => (
                  <DropdownMenuRadioItem
                    className="min-h-11"
                    closeOnClick
                    key={angle}
                    value={angle}
                  >
                    {angle === "automatic" ? "Automatic" : `${angle}°`}
                  </DropdownMenuRadioItem>
                ))}
              </DropdownMenuRadioGroup>
            </DropdownMenuContent>
          </DropdownMenu>
        </div>
        <p>
          To confirm the framing, open Room viewer on a laptop. It shows the
          stream as the room receives it.
        </p>
        {orientation !== "automatic" && (
          <p>Keep this tab visible while streaming with manual orientation.</p>
        )}
      </FieldSet>
      {cameras.length > 1 && (
        <Field>
          <FieldLabel htmlFor="camera-device">Camera</FieldLabel>
          <NativeSelect
            id="camera-device"
            className="[&_select]:min-h-11"
            value={activeCameraId ?? ""}
            disabled={rotating}
            onChange={(event) => {
              const selectedDeviceId = event.currentTarget.value;
              if (selectedDeviceId)
                void session.current?.switchCamera(selectedDeviceId);
            }}
          >
            <NativeSelectOption value="" disabled>
              Select a camera
            </NativeSelectOption>
            {cameras.map((camera) => (
              <NativeSelectOption key={camera.deviceId} value={camera.deviceId}>
                {camera.name}
              </NativeSelectOption>
            ))}
          </NativeSelect>
        </Field>
      )}
      {zoom && (
        <Field orientation="horizontal">
          <FieldTitle id="camera-zoom-label">Zoom</FieldTitle>
          <Slider
            aria-labelledby="camera-zoom-label"
            className="min-w-0 flex-1"
            min={zoom.range.min}
            max={zoom.range.max}
            step={zoom.range.step}
            largeStep={zoom.range.step * 10}
            value={zoom.value}
            onValueChange={(value) => void session.current?.changeZoom(value)}
          />
        </Field>
      )}
      <p className="phone-status" role="status">
        {status}
      </p>
      {cameraState === "idle" && (
        <p className="phone-hint">
          Starting asks your browser for camera access. Allow it when prompted.
        </p>
      )}
      <Button
        className="stream-button"
        variant={cameraState === "streaming" ? "stop" : "default"}
        type="button"
        disabled={cameraState === "starting"}
        onClick={() => {
          if (cameraState === "streaming") {
            sendCameraEvent({ type: "STOP" });
            setStatus("Not streaming.");
          } else {
            sendCameraEvent({ type: "START" });
          }
        }}
      >
        {cameraState === "streaming"
          ? "Stop streaming"
          : cameraState === "starting"
            ? "Connecting…"
            : "Start streaming"}
      </Button>
    </section>
  );
}
