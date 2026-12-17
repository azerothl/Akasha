import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { useNotify } from "../notifications/useNotifyOnMessage";
import { startVoiceCapture, type VoiceCapture } from "../voiceCapture";

type Recording = { capture?: VoiceCapture };
type Options = {
  sessionId: string | null;
  active: boolean;
  port: number;
  en: boolean;
  send: (text: string, playReply?: (reply: string) => void) => void;
};

function audioUrl(audio: Blob) {
  return new Promise<string>((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(reader.result as string);
    reader.onerror = () => reject(reader.error);
    reader.readAsDataURL(audio);
  });
}

export function useVoiceMessage({ sessionId, active, port, en, send }: Options) {
  const notify = useNotify();
  const [phase, setPhase] = useState<"idle" | "requesting" | "recording" | "transcribing">("idle");
  const [inputs, setInputs] = useState<MediaDeviceInfo[]>([]);
  const [deviceId, setDeviceId] = useState("");
  const [readAloud, setReadAloud] = useState(false);
  const pendingReply = useRef<Recording | null>(null);
  const recording = phase === "recording";
  // WebView2 reveals device labels only once access has been granted. Never open
  // a stream just to populate the picker, or change the Windows default.
  useEffect(() => {
    const devices = navigator.mediaDevices;
    if (!active || !devices?.enumerateDevices) return;
    let disposed = false;
    const refresh = async () => {
      try {
        const available = (await devices.enumerateDevices()).filter(input =>
          input.kind === "audioinput" && input.deviceId && input.label &&
          input.deviceId !== "default" && input.deviceId !== "communications");
        if (disposed) return;
        setInputs(available);
        setDeviceId(id => available.some(input => input.deviceId === id) ? id : "");
      } catch {
        // The default microphone can still work without device enumeration.
      }
    };
    void refresh();
    devices.addEventListener?.("devicechange", refresh);
    return () => {
      disposed = true;
      devices.removeEventListener?.("devicechange", refresh);
    };
  }, [active, recording]);
  const current = useRef<Recording | null>(null);
  const player = useRef<HTMLAudioElement | null>(null);
  const latestSend = useRef(send);
  useLayoutEffect(() => { latestSend.current = send; }, [send]);

  // A device permission prompt or a transcription can outlive the original chat.
  useLayoutEffect(() => {
    setPhase("idle");
    setReadAloud(false);
    return () => {
      pendingReply.current = null;
      current.current?.capture?.cancel();
      current.current = null;
      player.current?.pause();
      player.current = null;
    };
  }, [sessionId, active]);

  function cancel() {
    current.current?.capture?.cancel();
    current.current = null;
    setReadAloud(false);
    setPhase("idle");
  }

  async function toggle() {
    if (!active) return;
    if (!current.current) {
      const job: Recording = {};
      pendingReply.current = null;
      current.current = job;
      player.current?.pause();
      player.current = null;
      setPhase("requesting");
      const failed = () => {
        if (current.current !== job) return;
        cancel();
        notify({ level: "error", source: "chat", title: en
          ? "Microphone unavailable. Check your input device and microphone permissions."
          : "Microphone indisponible. Vérifiez le périphérique et l’autorisation d’accès au micro." });
      };
      try {
        const capture = await startVoiceCapture(failed, deviceId);
        if (current.current !== job) return capture.cancel();
        job.capture = capture;
        setPhase("recording");
      } catch { failed(); }
      return;
    }

    const job = current.current;
    const capture = job.capture;
    if (!capture) return;
    job.capture = undefined;
    setPhase("transcribing");
    try {
      const dataUrl = await audioUrl(await capture.stop());
      if (current.current !== job) return;
      const result = await invoke<{ text?: string }>("voice_stt_transcribe", {
        port, payload: { data_url: dataUrl },
      });
      if (current.current !== job) return;
      const text = result?.text?.trim();
      if (text && readAloud) {
        // A loopback TTS service may forward text to a remote provider.
        // Permission belongs to this one reply, never to the next task.
        pendingReply.current = job;
        latestSend.current(text, reply => {
          if (pendingReply.current !== job) return;
          pendingReply.current = null;
          void speak(reply);
        });
      } else if (text) latestSend.current(text);
      else notify({ level: "info", source: "chat", title: en
        ? "No speech detected. Check the microphone and input level."
        : "Aucune parole détectée. Vérifiez le micro sélectionné et son niveau d’entrée." });
    } catch {
      if (current.current === job) notify({ level: "error", source: "chat", title: en
        ? "Transcription failed. Check the speech recognition service."
        : "Transcription impossible. Vérifiez le service de reconnaissance vocale." });
    } finally {
      if (current.current === job) cancel();
    }
  }

  async function speak(text: string) {
    player.current?.pause();
    const audio = new Audio();
    player.current = audio;
    try {
      const result = await invoke<{ data_url?: string }>("voice_tts", { port, text });
      if (player.current !== audio) return;
      if (!result?.data_url?.startsWith("data:audio/")) throw new Error("Missing audio");
      audio.src = result.data_url;
      await audio.play();
    } catch {
      if (player.current === audio) notify({ level: "warning", source: "chat", title: en
        ? "Could not play the reply. Check the speech synthesis service."
        : "Lecture impossible. Vérifiez le service de synthèse vocale." });
    }
  }

  return { phase, toggle, cancel, readAloud, setReadAloud, inputs, deviceId, setDeviceId };
}
