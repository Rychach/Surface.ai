package com.cloudsurf.mobile

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class ServerUrlTest {
    @Test fun localServerUsesTheNextPort() {
        assertEquals("ws://192.168.4.24:8788/", buildVoiceWebSocketUrl("http://192.168.4.24:8787", false))
        assertEquals("ws://localhost:8788/", buildVoiceWebSocketUrl("http://localhost:8787", false))
    }

    @Test fun publicHttpsServerUsesTheVoicePathOnTheSameHost() {
        assertEquals("wss://voice.example.com/voice", buildVoiceWebSocketUrl("https://voice.example.com", false))
        assertEquals("wss://voice.example.com/voice?hands_free=1", buildVoiceWebSocketUrl("https://voice.example.com", true))
    }

    @Test fun anExplicitPortAlwaysMeansTheNextPort() {
        assertEquals("wss://voice.example.com:8444/", buildVoiceWebSocketUrl("https://voice.example.com:8443", false))
    }

    @Test fun plainHostWithoutAPortFallsBackToTheDefaultVoicePort() {
        assertEquals("ws://myserver.local:8788/", buildVoiceWebSocketUrl("http://myserver.local", false))
    }

    @Test fun handsFreeIsPassedAsAQueryParameter() {
        assertEquals("ws://localhost:8788/?hands_free=1", buildVoiceWebSocketUrl("http://localhost:8787", true))
    }

    @Test fun nonsenseAddressesAreRejected() {
        assertNull(buildVoiceWebSocketUrl("not a url", false))
        assertNull(buildVoiceWebSocketUrl("", false))
    }

    @Test fun typedAddressesAreTidied() {
        assertEquals("http://192.168.4.24:8787", normalizeServerUrl("  192.168.4.24:8787/ "))
        assertEquals("https://voice.example.com", normalizeServerUrl("https://voice.example.com/"))
        assertEquals("", normalizeServerUrl("   "))
    }
}
