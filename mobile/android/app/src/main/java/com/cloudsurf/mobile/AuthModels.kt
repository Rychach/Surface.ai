package com.cloudsurf.mobile

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable

@Serializable
data class AccountPublic(val name: String, val email: String)

@Serializable
data class RegisterRequest(val name: String, val email: String, val password: String)

@Serializable
data class RegisterResponse(
    @SerialName("pending_token") val pendingToken: String,
    @SerialName("totp_secret") val totpSecret: String,
    @SerialName("totp_uri") val totpUri: String,
    val account: AccountPublic,
    @SerialName("mfa_required") val mfaRequired: Boolean = true
)

@Serializable
data class ConfirmEnrollmentRequest(
    @SerialName("pending_token") val pendingToken: String,
    val code: String
)

@Serializable
data class EnrollmentCompleteResponse(
    val token: String,
    val account: AccountPublic,
    @SerialName("recovery_codes") val recoveryCodes: List<String>
)

@Serializable
data class LoginRequest(val email: String, val password: String)

@Serializable
data class LoginChallengeResponse(
    @SerialName("pending_token") val pendingToken: String,
    @SerialName("mfa_required") val mfaRequired: Boolean
)

@Serializable
data class VerifyMfaRequest(
    @SerialName("pending_token") val pendingToken: String,
    val code: String
)

@Serializable
data class AuthResponse(val token: String, val account: AccountPublic)

@Serializable
data class AuthErrorBody(val error: String)
