package com.cloudsurf.surface

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class WakePhraseTest {
    @Test fun wakesOnHeyMarieAndCommonMishearings() {
        for (text in listOf("Hey Marie", "hey, marie!", "Okay Marie next song", "hi mary", "Hey Maria where am I", "heymarie")) {
            assertTrue("should wake on \"$text\"", WakePhrase.contains(text))
        }
    }

    @Test fun ignoresTheNameWithoutAGreeting() {
        for (text in listOf("marie", "I met Marie at the cafe", "mary had a little lamb", "hey there", "hey surface")) {
            assertFalse("should not wake on \"$text\"", WakePhrase.contains(text))
        }
    }

    @Test fun keepsWhatWasSaidAfterThePhrase() {
        assertEquals("next song", WakePhrase.remainder("Hey Marie next song"))
        assertEquals("", WakePhrase.remainder("hey marie"))
    }

    @Test fun signInCodesAreNotReadOut() {
        assertEquals("Your verification code is (a code, not read out).", SurfaceNotificationListener.withoutCodes("Your verification code is 482 913."))
        assertEquals("Meet at 1450 Mission St at 6", SurfaceNotificationListener.withoutCodes("Meet at 1450 Mission St at 6"))
    }
}
