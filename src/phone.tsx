import { useMachine } from "@xstate/react";
import {
  RectangleHorizontalIcon,
  RectangleVerticalIcon,
  RotateCwIcon,
  VideoIcon,
} from "lucide-react";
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
import { Toggle } from "@/components/ui/toggle";
import {
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@/components/ui/tooltip";
import { phoneCameraMachine } from "./phone-camera-machine.js";
import {
  type CameraControls,
  startCameraSession,
  type VideoFlow,
  type VideoOrientation,
} from "./phone-camera-session.js";
import type { ClaimRoomConnection, RoomConnection } from "./room-connection.js";
import "./phone.css";

const orientationOptions = {
  automatic: { label: "Automatic", Icon: VideoIcon },
  portrait: { label: "Portrait", Icon: RectangleVerticalIcon },
  landscape: { label: "Landscape", Icon: RectangleHorizontalIcon },
} satisfies Record<
  VideoOrientation,
  { label: string; Icon: typeof RectangleVerticalIcon }
>;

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
  const [flipped, setFlipped] = useState(false);
  const flippedRef = useRef(false);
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
          isFlipped: () => flippedRef.current,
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

  const { label: orientationLabel, Icon: OrientationIcon } =
    orientationOptions[orientation];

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
              label={`Video orientation: ${orientationLabel}`}
              tooltip="Change video orientation"
              variant="outline"
              disabled={cameraState !== "idle"}
            >
              <OrientationIcon aria-hidden="true" />
            </DropdownMenuIconTrigger>
            <DropdownMenuContent className="min-w-42" collisionPadding={12}>
              <DropdownMenuRadioGroup
                aria-label="Video orientation"
                value={orientation}
                onValueChange={(selectedOrientation) => {
                  if (
                    selectedOrientation !== "automatic" &&
                    selectedOrientation !== "portrait" &&
                    selectedOrientation !== "landscape"
                  )
                    return;
                  orientationRef.current = selectedOrientation;
                  setOrientation(selectedOrientation);
                }}
              >
                {(["automatic", "portrait", "landscape"] as const).map(
                  (option) => {
                    const { label, Icon } = orientationOptions[option];
                    return (
                      <DropdownMenuRadioItem
                        className="min-h-11"
                        closeOnClick
                        key={option}
                        value={option}
                      >
                        <Icon aria-hidden="true" />
                        {label}
                      </DropdownMenuRadioItem>
                    );
                  },
                )}
              </DropdownMenuRadioGroup>
            </DropdownMenuContent>
          </DropdownMenu>
          <Tooltip>
            <TooltipTrigger
              render={
                <Toggle
                  aria-label="Flip 180°"
                  className="size-11 aria-pressed:border-primary aria-pressed:bg-primary aria-pressed:text-primary-foreground"
                  variant="outline"
                  disabled={orientation === "automatic"}
                  pressed={orientation !== "automatic" && flipped}
                  onPressedChange={(pressed) => {
                    flippedRef.current = pressed;
                    setFlipped(pressed);
                  }}
                />
              }
            >
              <RotateCwIcon
                aria-hidden="true"
                className="group-aria-pressed/toggle:rotate-180"
              />
            </TooltipTrigger>
            <TooltipContent sideOffset={8}>Flip 180°</TooltipContent>
          </Tooltip>
        </div>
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
