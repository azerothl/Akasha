// @vitest-environment jsdom
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { invoke } from "@tauri-apps/api/core";
import { afterEach, expect, it, vi } from "vitest";
import { startVoiceCapture, type VoiceCapture } from "../voiceCapture";
import { useVoiceMessage } from "./useVoiceMessage";

const notify = vi.hoisted(() => vi.fn());
vi.mock("../notifications/useNotifyOnMessage", () => ({ useNotify: () => notify }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("../voiceCapture", () => ({ startVoiceCapture: vi.fn() }));

afterEach(() => {
  cleanup();
  vi.resetAllMocks();
  vi.unstubAllGlobals();
});

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((done) => { resolve = done; });
  return { promise, resolve };
}

function setup() {
  const props = { sessionId: "first", active: true, port: 4321, en: false, send: vi.fn() };
  const hook = renderHook(useVoiceMessage, { initialProps: props });
  // Start without waiting so the test can switch threads while the request is pending.
  function toggle() {
    let task!: Promise<void>;
    act(() => { task = hook.result.current.toggle(); });
    return task;
  }
  return { ...hook, props, toggle };
}

function capture() {
  return {
    stop: vi.fn(async () => new Blob(["abc"], { type: "audio/webm" })),
    cancel: vi.fn(),
  };
}

it("cancels a late microphone grant without interrupting the new thread's recording", async () => {
  const permission = deferred<VoiceCapture>();
  const first = capture();
  const second = capture();
  vi.mocked(startVoiceCapture).mockReturnValueOnce(permission.promise).mockResolvedValueOnce(second);
  const { result, props, rerender, toggle } = setup();
  const waiting = toggle();
  expect(result.current.phase).toBe("requesting");
  rerender({ ...props, sessionId: "second" });
  expect(result.current.phase).toBe("idle");
  await act(() => result.current.toggle());
  await act(async () => { permission.resolve(first); await waiting; });
  expect(first.cancel).toHaveBeenCalledTimes(1);
  expect(second.cancel).not.toHaveBeenCalled();
  expect(result.current.phase).toBe("recording");
  expect(invoke).not.toHaveBeenCalled();
  expect(notify).not.toHaveBeenCalled();
});

it("does not submit a recording that finishes after the thread changes", async () => {
  const audio = deferred<Blob>();
  vi.mocked(startVoiceCapture).mockResolvedValue({ stop: () => audio.promise, cancel: vi.fn() });
  const { result, props, rerender, toggle } = setup();
  await act(() => result.current.toggle());
  const stopping = toggle();
  rerender({ ...props, sessionId: "second" });
  await act(async () => { audio.resolve(new Blob(["old"])); await stopping; });
  expect(invoke).not.toHaveBeenCalled();
  expect(props.send).not.toHaveBeenCalled();
  expect(result.current.phase).toBe("idle");
});

it("discards a late transcription even if the original thread is reopened", async () => {
  const transcript = deferred<{ text: string }>();
  vi.mocked(invoke).mockReturnValueOnce(transcript.promise);
  vi.mocked(startVoiceCapture).mockResolvedValue(capture());
  const { result, props, rerender, toggle } = setup();
  await act(() => result.current.toggle());
  const stopping = toggle();
  await waitFor(() => expect(invoke).toHaveBeenCalledTimes(1));
  rerender({ ...props, sessionId: "second" });
  rerender(props);
  await act(async () => { transcript.resolve({ text: "Old recording" }); await stopping; });
  expect(props.send).not.toHaveBeenCalled();
  expect(notify).not.toHaveBeenCalled();
  expect(result.current.phase).toBe("idle");
});

it("transcribes and sends only once on repeated stop clicks, using the latest sender", async () => {
  const recording = capture();
  vi.mocked(startVoiceCapture).mockResolvedValue(recording);
  vi.mocked(invoke).mockResolvedValueOnce({ text: "  Bonjour  " });
  const { result, props, rerender, toggle } = setup();
  await act(() => result.current.toggle());
  const stopping = toggle();
  expect(result.current.phase).toBe("transcribing");
  const send = vi.fn();
  rerender({ ...props, send });
  await act(async () => {
    await result.current.toggle();
    await stopping;
  });
  expect(recording.stop).toHaveBeenCalledTimes(1);
  expect(invoke).toHaveBeenCalledTimes(1);
  expect(invoke).toHaveBeenCalledWith("voice_stt_transcribe", {
    port: props.port, payload: { data_url: "data:audio/webm;base64,YWJj" },
  });
  expect(send).toHaveBeenCalledTimes(1);
  expect(send).toHaveBeenCalledWith("Bonjour");
  expect(props.send).not.toHaveBeenCalled();
  expect(result.current.phase).toBe("idle");
});

it("lists granted inputs without opening them and updates the selection on disconnect", async () => {
  const devices = Object.assign(new EventTarget(), {
    enumerateDevices: vi.fn(async () => [
      { kind: "audioinput", deviceId: "default", label: "Default" },
      { kind: "audioinput", deviceId: "usb", label: "USB" },
      { kind: "audioinput", deviceId: "cam", label: "Camera microphone" },
      { kind: "audioinput", deviceId: "", label: "" },
      { kind: "videoinput", deviceId: "video", label: "Camera" },
    ]),
  });
  vi.stubGlobal("navigator", { mediaDevices: devices });
  vi.mocked(startVoiceCapture).mockResolvedValue(capture());
  const { result } = setup();
  await waitFor(() => expect(result.current.inputs.map(input => input.deviceId)).toEqual(["usb", "cam"]));
  expect(startVoiceCapture).not.toHaveBeenCalled();
  act(() => result.current.setDeviceId("usb"));
  await act(() => result.current.toggle());
  expect(startVoiceCapture).toHaveBeenCalledWith(expect.any(Function), "usb");
  await act(async () => result.current.cancel());
  devices.enumerateDevices.mockResolvedValue([]);
  devices.dispatchEvent(new Event("devicechange"));
  await waitFor(() => expect(result.current.deviceId).toBe(""));
  expect(startVoiceCapture).toHaveBeenCalledTimes(1);
});

it("reports an empty transcript without sending a chat message", async () => {
  vi.mocked(startVoiceCapture).mockResolvedValue(capture());
  vi.mocked(invoke).mockResolvedValueOnce({ text: " " });
  const { result, props } = setup();
  await act(() => result.current.toggle());
  await act(() => result.current.toggle());
  expect(props.send).not.toHaveBeenCalled();
  expect(notify).toHaveBeenCalledWith(expect.objectContaining({ title: expect.stringContaining("Aucune parole") }));
  expect(result.current.phase).toBe("idle");
});

function mockAudio() {
  const pause = vi.fn();
  const play = vi.fn(async () => {});
  vi.stubGlobal("Audio", class { pause = pause; play = play; });
  return { pause, play };
}

async function requestVoiceReply() {
  vi.mocked(startVoiceCapture).mockResolvedValue(capture());
  vi.mocked(invoke).mockResolvedValueOnce({ text: "Bonjour" });
  const hook = setup();
  await act(() => hook.result.current.toggle());
  expect(hook.result.current.readAloud).toBe(false);
  act(() => hook.result.current.setReadAloud(true));
  await act(() => hook.result.current.toggle());
  expect(hook.result.current.readAloud).toBe(false);
  const speak = hook.props.send.mock.calls[0][1] as (text: string) => void;
  expect(speak).toBeTypeOf("function");
  return { ...hook, speak };
}

it("revokes unused speech synthesis permission when leaving a conversation", async () => {
  const { speak, rerender, props } = await requestVoiceReply();
  rerender({ ...props, active: false });
  rerender(props);
  speak("Réponse");
  expect(invoke).toHaveBeenCalledTimes(1); // STT only
});

it("ignores speech synthesis completed after a thread change", async () => {
  const { play } = mockAudio();
  const { speak, props, rerender } = await requestVoiceReply();
  const synthesis = deferred<{ data_url: string }>();
  vi.mocked(invoke).mockReturnValueOnce(synthesis.promise);
  speak("Réponse");
  expect(invoke).toHaveBeenCalledWith("voice_tts", { port: props.port, text: "Réponse" });
  rerender({ ...props, sessionId: "second" });
  synthesis.resolve({ data_url: "data:audio/wav;base64,YWJj" });
  await synthesis.promise;
  expect(play).not.toHaveBeenCalled();
  expect(notify).not.toHaveBeenCalled();
});

it("plays a current reply and pauses it on leaving the discussion", async () => {
  const { play, pause } = mockAudio();
  const { speak, props, rerender } = await requestVoiceReply();
  vi.mocked(invoke).mockResolvedValueOnce({ data_url: "data:audio/wav;base64,YWJj" });
  speak("Réponse");
  speak("Autre réponse");
  await waitFor(() => expect(play).toHaveBeenCalledTimes(1));
  expect(invoke).toHaveBeenCalledTimes(2); // one STT and one TTS
  expect(play).toHaveBeenCalledTimes(1);
  rerender({ ...props, active: false });
  expect(pause).toHaveBeenCalledTimes(1);
});
