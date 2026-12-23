import { describe, expect, it } from "vitest";
import { orientedFrameSize } from "../src/phone-orientation.js";

describe("phone camera rotation", () => {
  it.each([
    ["0", 1280, 720],
    ["90", 720, 1280],
    ["180", 1280, 720],
    ["270", 720, 1280],
  ] as const)(
    "swaps the frame dimensions at %s degrees",
    (angle, width, height) => {
      expect(orientedFrameSize(1280, 720, angle)).toEqual({ width, height });
    },
  );
});
