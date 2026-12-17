import { afterEach, expect, it, vi } from "vitest";
import { startVoiceCapture } from "./voiceCapture";

class Recorder {
  static isTypeSupported = (type: string) => type === "audio/webm;codecs=opus";
  mimeType: string;
  state = "inactive";
  ondataavailable: ((event: { data: Blob }) => void) | null = null;
  onerror: ((event: { error: Error }) => void) | null = null;
  onstop: (() => void) | null = null;

  constructor(_stream: unknown, options?: MediaRecorderOptions) {
    this.mimeType = options?.mimeType ?? "audio/mp4";
  }
  start() { this.state = "recording"; }
  stop() { this.state = "inactive"; }
  emit(text: string, type = "") {
    this.ondataavailable?.({ data: new Blob([text], { type }) });
  }
}

function microphone() {
  const tracks = Array.from({ length: 2 }, () => ({
    stop: vi.fn(),
    onended: null as (() => void) | null,
    readyState: "live",
  }));
  const getUserMedia = vi.fn(async () => ({ getTracks: () => tracks }));
  const recorders: Recorder[] = [];
  vi.stubGlobal("navigator", { mediaDevices: { getUserMedia } });
  vi.stubGlobal("MediaRecorder", class extends Recorder {
    constructor(stream: unknown, options?: MediaRecorderOptions) {
      super(stream, options);
      recorders.push(this);
    }
  });
  const expectReleased = () => {
    for (const track of tracks) {
      expect(track.stop).toHaveBeenCalledTimes(1);
      expect(track.onended).toBeNull();
    }
  };
  return { tracks, getUserMedia, recorders, expectReleased };
}

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

it("waits for the final fragment even when stop immediately follows start", async () => {
  const { getUserMedia, recorders, expectReleased } = microphone();
  const capture = await startVoiceCapture();
  expect(getUserMedia).toHaveBeenCalledWith({ audio: true });
  const done = capture.stop();
  expect(capture.stop()).toBe(done);
  recorders[0].emit("");
  recorders[0].emit("short");
  recorders[0].onstop?.();
  const audio = await done;
  expect(audio.type).toBe("audio/webm;codecs=opus");
  expect(await audio.text()).toBe("short");
  capture.cancel();
  expectReleased();
});

it("requests the selected input without silently substituting another microphone", async () => {
  const { getUserMedia, expectReleased } = microphone();
  const capture = await startVoiceCapture(undefined, "usb");
  expect(getUserMedia).toHaveBeenCalledWith({ audio: { deviceId: { exact: "usb" } } });
  capture.cancel();
  expectReleased();
});

it("joins fragments in order and preserves the actual format selected by the browser", async () => {
  const { recorders } = microphone();
  vi.spyOn(Recorder, "isTypeSupported").mockReturnValue(false);
  const capture = await startVoiceCapture();
  recorders[0].emit("first", "audio/mp4");
  const done = capture.stop();
  recorders[0].emit("last", "audio/mp4");
  recorders[0].onstop?.();
  const audio = await done;
  expect(audio.type).toBe("audio/mp4");
  expect(await audio.text()).toBe("firstlast");
});

it("propagates denied microphone permission without constructing a recorder", async () => {
  const { getUserMedia, recorders } = microphone();
  const error = new DOMException("Permission denied", "NotAllowedError");
  getUserMedia.mockRejectedValueOnce(error);
  await expect(startVoiceCapture()).rejects.toBe(error);
  expect(recorders).toHaveLength(0);
});

it.each(["constructor", "start", "stop"])("releases every track when %s throws", async (phase) => {
  const { expectReleased } = microphone();
  const error = new Error("Recorder failed");
  const fail = () => { throw error; };
  if (phase === "constructor") {
    vi.stubGlobal("MediaRecorder", class { constructor() { fail(); } });
  } else {
    vi.spyOn(Recorder.prototype, phase === "start" ? "start" : "stop").mockImplementation(fail);
  }
  await expect(startVoiceCapture().then((capture) => capture.stop())).rejects.toBe(error);
  expectReleased();
});

it.each(["device", "recorder", "stop"])("reports unexpected %s failure exactly once before stop", async (phase) => {
  const { tracks, recorders, expectReleased } = microphone();
  const onFailure = vi.fn();
  const capture = await startVoiceCapture(onFailure);
  if (phase === "device") tracks[0].onended?.();
  if (phase === "recorder") recorders[0].onerror?.({ error: new Error("Encoder failure") });
  recorders[0].onstop?.();
  expect(onFailure).toHaveBeenCalledTimes(1);
  await expect(capture.stop()).rejects.toBe(onFailure.mock.calls[0][0]);
  expectReleased();
});

it("discards fragments on cancellation and ignores late events", async () => {
  const { recorders, expectReleased } = microphone();
  const onFailure = vi.fn();
  const capture = await startVoiceCapture(onFailure);
  recorders[0].emit("discard");
  capture.cancel();
  capture.cancel();
  recorders[0].emit("late");
  recorders[0].onstop?.();
  await expect(capture.stop()).rejects.toMatchObject({ name: "AbortError" });
  expect(onFailure).not.toHaveBeenCalled();
  expectReleased();
});

it.each(["cancel", "empty", "error", "timeout"])("rejects a pending stop on %s and frees the mic", async (phase) => {
  vi.useFakeTimers();
  const { recorders, expectReleased } = microphone();
  const onFailure = vi.fn();
  const capture = await startVoiceCapture(onFailure);
  const done = capture.stop();
  if (phase === "cancel") capture.cancel();
  if (phase === "empty") recorders[0].onstop?.();
  if (phase === "error") recorders[0].onerror?.({ error: new Error("Finalization failed") });
  if (phase === "timeout") vi.runAllTimers();
  await expect(done).rejects.toBeDefined();
  expect(onFailure).not.toHaveBeenCalled();
  expectReleased();
});
