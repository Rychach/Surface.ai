package com.cloudsurf.mobile

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class WakePhraseTest {
    @Test fun wakesOnHeyMarieAndCommonMishearings() {
        for (text in listOf("Hey Marie", "hey, marie!", "Okay Marie open my garage", "hi mary", "Hey Maria where am I", "heymarie")) {
            assertTrue("should wake on \"$text\"", WakePhrase.contains(text))
        }
    }

    @Test fun ignoresTheNameWithoutAGreetingAndTheOldPhrase() {
        for (text in listOf("marie", "I met Marie at the cafe", "mary had a little lamb", "hey there", "hey surface")) {
            assertFalse("should not wake on \"$text\"", WakePhrase.contains(text))
        }
    }

    @Test fun keepsWhatWasSaidAfterThePhrase() {
        assertEquals("open my garage", WakePhrase.remainder("Hey Marie open my garage"))
    }
}
