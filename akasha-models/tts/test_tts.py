import unittest
from pathlib import Path
from unittest.mock import patch

from fastapi import HTTPException

if __package__:
    from . import server
else:
    import server


class SynthesisTests(unittest.IsolatedAsyncioTestCase):
    async def test_handshake_error_does_not_expose_provider_url(self):
        class HandshakeError(Exception):
            status = 403

        class Refused:
            path = None

            async def save(self, path):
                self.path = Path(path)
                raise HandshakeError("wss://provider.invalid/?token=test")

        provider = Refused()
        with patch.object(server.edge_tts, "Communicate", return_value=provider):
            with self.assertRaises(HTTPException) as error:
                await server.tts(server.TTSRequest(text="Bonjour"))
        self.assertEqual(error.exception.status_code, 502)
        self.assertEqual(error.exception.detail, "Voice synthesis failed (Edge TTS HTTP 403)")
        self.assertFalse(provider.path.exists())

    async def test_blank_message_never_reaches_provider(self):
        with patch.object(server.edge_tts, "Communicate") as client:
            with self.assertRaises(HTTPException) as error:
                await server.tts(server.TTSRequest(text="  "))
        self.assertEqual(error.exception.status_code, 400)
        client.assert_not_called()
