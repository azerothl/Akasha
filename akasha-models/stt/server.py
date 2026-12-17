"""
STT HTTP server for Akasha voice_router.
POST /stt with raw audio bytes. PyAV detects the format (WAV, WebM, Ogg,
MP3, MP4, FLAC, etc.) from the in-memory stream.
Response: JSON {"text": "..."}.
Uses faster-whisper (lightweight Whisper).
"""
import io
import os
from contextlib import asynccontextmanager

from av.error import FFmpegError
from fastapi import FastAPI, HTTPException, Request
from faster_whisper.audio import decode_audio

HOST = os.environ.get("STT_HOST", "0.0.0.0")
PORT = int(os.environ.get("STT_PORT", "8766"))
# Model: tiny, base, small, medium, large-v2, etc.
WHISPER_MODEL = os.environ.get("WHISPER_MODEL", "base")


@asynccontextmanager
async def lifespan(app: FastAPI):
    # Load model at startup
    from faster_whisper import WhisperModel
    app.state.model = WhisperModel(WHISPER_MODEL, device="cpu", compute_type="int8")
    yield
    # cleanup


app = FastAPI(title="Akasha STT", lifespan=lifespan)


@app.post("/stt")
async def stt(request: Request):
    body = await request.body()
    if not body:
        return {"text": ""}
    try:
        audio = decode_audio(io.BytesIO(body))
    except (FFmpegError, ValueError, IndexError) as exc:
        raise HTTPException(status_code=400, detail="Invalid or unsupported audio") from exc
    # Avoid hallucinations on digital silence. For live inputs, discriminate
    # speech from background noise with Whisper's VAD, not a volume threshold.
    if not audio.any():
        return {"text": ""}
    try:
        segments, _ = request.app.state.model.transcribe(
            audio, language=None, beam_size=1, vad_filter=True
        )
        return {"text": " ".join(s.text for s in segments).strip()}
    except Exception as e:
        raise HTTPException(status_code=500, detail=str(e)) from e


@app.get("/health")
async def health():
    return {"status": "ok"}


if __name__ == "__main__":
    import uvicorn
    uvicorn.run(app, host=HOST, port=PORT)
