import { fromCallback, setup } from "xstate";

export type CameraSessionEvent = { type: "FAIL" } | { type: "PUBLISHED" };

type SessionInput = {
  start: (send: (event: CameraSessionEvent) => void) => () => void;
};

export const phoneCameraMachine = setup({
  types: {} as {
    input: SessionInput;
    context: SessionInput;
    events: { type: "START" } | { type: "STOP" } | CameraSessionEvent;
  },
  actors: {
    cameraSession: fromCallback<{ type: "STOP" }, SessionInput>(
      ({ input, sendBack }) => input.start(sendBack),
    ),
  },
}).createMachine({
  initial: "idle",
  context: ({ input }) => input,
  states: {
    idle: { on: { START: "active" } },
    active: {
      invoke: { src: "cameraSession", input: ({ context }) => context },
      initial: "starting",
      on: { STOP: "idle", FAIL: "idle" },
      states: {
        starting: { on: { PUBLISHED: "streaming" } },
        streaming: {},
      },
    },
  },
});
