export type VoiceCapture = {
  stop: () => Promise<Blob>;
  cancel: () => void;
};

/** Record one utterance locally. Only an explicit stop returns audio to the caller. */
export async function startVoiceCapture(
  onFailure?: (cause: unknown) => void,
  deviceId?: string,
): Promise<VoiceCapture> {
  if (!globalThis.navigator?.mediaDevices?.getUserMedia || typeof MediaRecorder === "undefined") {
    throw new DOMException("Microphone recording is not supported", "NotSupportedError");
  }
  const mimeType = ["audio/webm;codecs=opus", "audio/webm", "audio/ogg;codecs=opus", "audio/mp4"]
    .find((type) => MediaRecorder.isTypeSupported?.(type));
  const stream = await navigator.mediaDevices.getUserMedia({
    audio: deviceId ? { deviceId: { exact: deviceId } } : true,
  });
  const tracks = stream.getTracks();
  const chunks: Blob[] = [];
  let recorder: MediaRecorder;
  let closed = false;
  let failure: unknown;
  let result: Promise<Blob> | undefined;
  let pending: { resolve: (audio: Blob) => void; reject: (cause: unknown) => void } | undefined;
  let timeout: ReturnType<typeof setTimeout> | undefined;

  function release() {
    closed = true;
    clearTimeout(timeout);
    chunks.length = 0;
    if (recorder) {
      recorder.ondataavailable = recorder.onerror = recorder.onstop = null;
      if (!pending && recorder.state !== "inactive") {
        try {
          recorder.stop();
        } catch {
          // A disconnected device may have already stopped the recorder.
        }
      }
    }
    for (const track of tracks) {
      track.onended = null;
      track.stop();
    }
  }

  function fail(cause: unknown, notify = true) {
    if (closed) return;
    failure = cause;
    release();
    if (pending) pending.reject(cause);
    else if (notify) onFailure?.(cause);
  }

  try {
    if (!tracks.length || tracks.some((track) => track.readyState === "ended")) {
      throw new DOMException("No live microphone track", "NotReadableError");
    }
    recorder = new MediaRecorder(stream, mimeType ? { mimeType } : undefined);
    for (const track of tracks) {
      track.onended = () => fail(new DOMException("Microphone disconnected", "NotReadableError"));
    }
    recorder.onerror = (event) => fail("error" in event ? event.error : new Error("Recording failed"));
    recorder.ondataavailable = ({ data }) => {
      if (!closed && data.size) chunks.push(data);
    };
    recorder.onstop = () => {
      if (!pending) return fail(new Error("Recording stopped unexpectedly"));
      if (!chunks.length) return fail(new Error("No audio recorded"));
      // The final dataavailable event is asynchronous, even for a very short recording.
      const audio = new Blob(chunks, { type: chunks[0].type || recorder.mimeType || mimeType });
      release();
      pending.resolve(audio);
    };
    recorder.start();
  } catch (cause) {
    release();
    throw cause;
  }

  function stop(): Promise<Blob> {
    if (result) return result;
    if (closed) return Promise.reject(failure);
    // Don't create a rejecting promise while the caller is still recording.
    result = new Promise<Blob>((resolve, reject) => {
      pending = { resolve, reject };
    });
    timeout = setTimeout(() => fail(new DOMException("Recording did not stop", "TimeoutError")), 5000);
    try {
      recorder.stop();
    } catch (cause) {
      fail(cause);
    }
    return result;
  }

  return { stop, cancel: () => fail(new DOMException("Recording cancelled", "AbortError"), false) };
}
