import io
import unittest
import wave
from types import SimpleNamespace
from unittest.mock import patch

import av
import httpx
import numpy as np

if __package__:
    from .server import app
else:
    from server import app


def wav(samples):
    buffer = io.BytesIO()
    with wave.open(buffer, "wb") as stream:
        stream.setparams((1, 2, 16000, 0, "NONE", "NONE"))
        stream.writeframes(samples.astype("<i2").tobytes())
    return buffer.getvalue()


def silent_webm():
    buffer = io.BytesIO()
    with av.open(buffer, mode="w", format="webm") as container:
        stream = container.add_stream("libopus", rate=48000)
        stream.layout = "mono"
        frame = av.AudioFrame.from_ndarray(np.zeros((1, 4800), dtype=np.int16), format="s16", layout="mono")
        frame.sample_rate = 48000
        container.mux(stream.encode(frame))
        container.mux(stream.encode(None))
    return buffer.getvalue()


class TranscriptionTests(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        # Exercise the real HTTP handler and decoder without loading a model.
        self.model = self.enterContext(patch("faster_whisper.WhisperModel")).return_value
        await self.enterAsyncContext(app.router.lifespan_context(app))
        self.client = await self.enterAsyncContext(
            httpx.AsyncClient(transport=httpx.ASGITransport(app=app), base_url="http://test")
        )

    async def test_silence_never_reaches_whisper(self):
        for mime, data in [
            ("audio/wav", b""),
            ("audio/wav", wav(np.zeros(1600, dtype=np.int16))),
            ("audio/webm;codecs=opus", silent_webm()),
        ]:
            with self.subTest(mime=mime, size=len(data)):
                response = await self.client.post("/stt", content=data, headers={"Content-Type": mime})
                self.assertEqual(response.status_code, 200)
                self.assertEqual(response.json(), {"text": ""})
                self.model.transcribe.assert_not_called()

    async def test_quiet_signal_is_passed_as_decoded_samples(self):
        samples = np.tile(np.array([0, 1, 0, -1], dtype=np.int16), 400)
        self.model.transcribe.return_value = ([SimpleNamespace(text=" Bonjour ")], None)
        response = await self.client.post("/stt", content=wav(samples), headers={"Content-Type": "audio/wav"})
        self.assertEqual(response.status_code, 200)
        self.assertEqual(response.json(), {"text": "Bonjour"})
        self.model.transcribe.assert_called_once()
        self.assertTrue(self.model.transcribe.call_args.kwargs["vad_filter"])
        audio = self.model.transcribe.call_args.args[0]
        self.assertIsInstance(audio, np.ndarray)
        self.assertTrue(np.array_equal(audio, samples.astype(np.float32) / 32768))

    async def test_invalid_audio_is_a_client_error(self):
        response = await self.client.post("/stt", content=b"not an audio stream", headers={"Content-Type": "audio/webm"})
        self.assertEqual(response.status_code, 400)
        self.model.transcribe.assert_not_called()


if __name__ == "__main__":
    unittest.main()
