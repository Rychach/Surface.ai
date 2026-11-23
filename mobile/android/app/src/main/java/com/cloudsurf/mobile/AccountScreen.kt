package com.cloudsurf.mobile

import android.graphics.Bitmap
import androidx.compose.foundation.Image
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.size
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.SegmentedButton
import androidx.compose.material3.SegmentedButtonDefaults
import androidx.compose.material3.SingleChoiceSegmentedButtonRow
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.google.zxing.BarcodeFormat
import com.google.zxing.qrcode.QRCodeWriter
import kotlinx.coroutines.launch

private enum class AccountMode(val label: String) {
    SIGN_IN("Sign in"),
    CREATE("Create account")
}

private sealed class AuthFlowStage {
    data object Credentials : AuthFlowStage()
    data class EnrollMfa(val pendingToken: String, val secret: String, val uri: String) : AuthFlowStage()
    data class VerifyLoginMfa(val pendingToken: String) : AuthFlowStage()
    data class RecoveryCodes(val codes: List<String>) : AuthFlowStage()
}

@Composable
fun AccountScreen(sessionStore: SessionTokenStore, serverUrl: String, onChangeServer: () -> Unit, onAuthenticated: () -> Unit) {
    val scope = rememberCoroutineScope()
    val client = remember(serverUrl) { AuthClient(serverUrl) }

    var mode by remember { mutableStateOf(AccountMode.CREATE) }
    var name by remember { mutableStateOf("") }
    var email by remember { mutableStateOf("") }
    var password by remember { mutableStateOf("") }
    var code by remember { mutableStateOf("") }
    var stage by remember { mutableStateOf<AuthFlowStage>(AuthFlowStage.Credentials) }
    var errorMessage by remember { mutableStateOf("") }
    var isLoading by remember { mutableStateOf(false) }
    var pendingToken by remember { mutableStateOf("") }
    var pendingAccount by remember { mutableStateOf<AccountPublic?>(null) }
    var pendingSessionToken by remember { mutableStateOf("") }

    Surface(color = SurfaceTheme.background) {
        when (val current = stage) {
            is AuthFlowStage.Credentials -> SurfaceScreen(
                title = if (mode == AccountMode.CREATE) "Create your rider account" else "Sign in to Surface",
                eyebrow = "Setup",
                content = listOf(
                    {
                        SurfaceCard {
                            Column(verticalArrangement = Arrangement.spacedBy(14.dp)) {
                                SingleChoiceSegmentedButtonRow(modifier = Modifier.fillMaxWidth()) {
                                    AccountMode.entries.forEachIndexed { index, value ->
                                        SegmentedButton(
                                            selected = mode == value,
                                            onClick = { mode = value },
                                            shape = SegmentedButtonDefaults.itemShape(index, AccountMode.entries.size)
                                        ) { Text(value.label) }
                                    }
                                }
                                if (mode == AccountMode.CREATE) {
                                    OutlinedTextField(value = name, onValueChange = { name = it }, label = { Text("Your name") }, modifier = Modifier.fillMaxWidth())
                                }
                                OutlinedTextField(
                                    value = email,
                                    onValueChange = { email = it },
                                    label = { Text("Email address") },
                                    keyboardOptions = androidx.compose.foundation.text.KeyboardOptions(keyboardType = KeyboardType.Email),
                                    modifier = Modifier.fillMaxWidth()
                                )
                                OutlinedTextField(
                                    value = password,
                                    onValueChange = { password = it },
                                    label = { Text(if (mode == AccountMode.CREATE) "Create password" else "Password") },
                                    visualTransformation = PasswordVisualTransformation(),
                                    keyboardOptions = androidx.compose.foundation.text.KeyboardOptions(keyboardType = KeyboardType.Password),
                                    modifier = Modifier.fillMaxWidth()
                                )
                                if (errorMessage.isNotEmpty()) {
                                    Text(errorMessage, color = Color(0xFFFF5A5F), fontSize = 13.sp)
                                }
                                Button(
                                    onClick = {
                                        errorMessage = ""
                                        isLoading = true
                                        scope.launch {
                                            try {
                                                if (mode == AccountMode.CREATE) {
                                                    val response = client.register(name, email, password)
                                                    pendingAccount = response.account
                                                    code = ""
                                                    if (response.mfaRequired) {
                                                        stage = AuthFlowStage.EnrollMfa(response.pendingToken, response.totpSecret, response.totpUri)
                                                    } else {
                                                        // The HUD server isn't enforcing two-factor codes right now,
                                                        // so finish setup immediately instead of showing a QR/code
                                                        // screen the server won't actually require.
                                                        val completed = client.confirmEnrollment(response.pendingToken, "")
                                                        pendingSessionToken = completed.token
                                                        stage = AuthFlowStage.RecoveryCodes(completed.recoveryCodes)
                                                    }
                                                } else {
                                                    val response = client.login(email, password)
                                                    code = ""
                                                    if (response.mfaRequired) {
                                                        stage = AuthFlowStage.VerifyLoginMfa(response.pendingToken)
                                                    } else {
                                                        val authResponse = client.verifyMfa(response.pendingToken, "")
                                                        sessionStore.token = authResponse.token
                                                        sessionStore.accountEmail = authResponse.account.email
                                                        sessionStore.accountName = authResponse.account.name
                                                        onAuthenticated()
                                                    }
                                                }
                                            } catch (error: Exception) {
                                                errorMessage = error.message ?: "Something went wrong."
                                            }
                                            isLoading = false
                                        }
                                    },
                                    modifier = Modifier.fillMaxWidth(),
                                    colors = ButtonDefaults.buttonColors(containerColor = SurfaceTheme.accent),
                                    enabled = !isLoading
                                ) {
                                    if (isLoading) CircularProgressIndicator(modifier = Modifier.size(18.dp), color = Color.White)
                                    else Text(if (mode == AccountMode.CREATE) "Create account" else "Continue")
                                }
                            }
                        }
                    },
                    {
                        Text(
                            "Two-factor codes are currently not required by this HUD server (temporarily disabled).",
                            color = SurfaceTheme.muted,
                            fontSize = 12.sp
                        )
                    },
                    {
                        // No inner padding so it lines up with the text above, and a full-height
                        // touch target so it is easy to tap.
                        androidx.compose.material3.TextButton(
                            onClick = onChangeServer,
                            contentPadding = androidx.compose.foundation.layout.PaddingValues(0.dp),
                            modifier = Modifier.heightIn(min = SurfaceTouchTarget)
                        ) {
                            Text("Server: $serverUrl \u00b7 Change", color = SurfaceTheme.accentText, fontSize = 13.sp)
                        }
                    }
                )
            )

            is AuthFlowStage.EnrollMfa -> SurfaceScreen(
                title = "Scan with your authenticator app",
                eyebrow = "Two-factor setup",
                content = listOf(
                    {
                        SurfaceCard {
                            Column(verticalArrangement = Arrangement.spacedBy(14.dp)) {
                                Text(
                                    "Scan this QR code with Google Authenticator, Authy, or 1Password, then enter the 6-digit code it shows.",
                                    color = SurfaceTheme.muted,
                                    fontSize = 13.sp
                                )
                                val qrBitmap = remember(current.uri) { generateQrBitmap(current.uri) }
                                qrBitmap?.let {
                                    Image(bitmap = it.asImageBitmap(), contentDescription = "TOTP QR code", modifier = Modifier.fillMaxWidth().height(220.dp))
                                }
                                Text("Can't scan? Enter manually:", color = SurfaceTheme.muted, fontSize = 11.sp)
                                Text(current.secret, fontFamily = androidx.compose.ui.text.font.FontFamily.Monospace, fontSize = 13.sp)
                                OutlinedTextField(value = code, onValueChange = { code = it }, label = { Text("123456") }, modifier = Modifier.fillMaxWidth())
                                if (errorMessage.isNotEmpty()) {
                                    Text(errorMessage, color = Color(0xFFFF5A5F), fontSize = 13.sp)
                                }
                                Button(
                                    onClick = {
                                        errorMessage = ""
                                        isLoading = true
                                        scope.launch {
                                            try {
                                                val response = client.confirmEnrollment(current.pendingToken, code)
                                                pendingAccount = response.account
                                                pendingSessionToken = response.token
                                                stage = AuthFlowStage.RecoveryCodes(response.recoveryCodes)
                                            } catch (error: Exception) {
                                                errorMessage = error.message ?: "Something went wrong."
                                            }
                                            isLoading = false
                                        }
                                    },
                                    modifier = Modifier.fillMaxWidth(),
                                    colors = ButtonDefaults.buttonColors(containerColor = SurfaceTheme.accent),
                                    enabled = !isLoading && code.length == 6
                                ) {
                                    if (isLoading) CircularProgressIndicator(modifier = Modifier.size(18.dp), color = Color.White)
                                    else Text("Verify and finish setup")
                                }
                            }
                        }
                    }
                )
            )

            is AuthFlowStage.VerifyLoginMfa -> SurfaceScreen(
                title = "Confirm it's you",
                eyebrow = "Two-factor verification",
                content = listOf(
                    {
                        SurfaceCard {
                            Column(verticalArrangement = Arrangement.spacedBy(14.dp)) {
                                Text("Enter your 6-digit code, or a recovery code.", color = SurfaceTheme.muted, fontSize = 13.sp)
                                OutlinedTextField(value = code, onValueChange = { code = it }, label = { Text("123456 or recovery code") }, modifier = Modifier.fillMaxWidth())
                                if (errorMessage.isNotEmpty()) {
                                    Text(errorMessage, color = Color(0xFFFF5A5F), fontSize = 13.sp)
                                }
                                Button(
                                    onClick = {
                                        errorMessage = ""
                                        isLoading = true
                                        scope.launch {
                                            try {
                                                val response = client.verifyMfa(current.pendingToken, code)
                                                sessionStore.token = response.token
                                                sessionStore.accountEmail = response.account.email
                                                sessionStore.accountName = response.account.name
                                                onAuthenticated()
                                            } catch (error: Exception) {
                                                errorMessage = error.message ?: "Something went wrong."
                                            }
                                            isLoading = false
                                        }
                                    },
                                    modifier = Modifier.fillMaxWidth(),
                                    colors = ButtonDefaults.buttonColors(containerColor = SurfaceTheme.accent),
                                    enabled = !isLoading && code.isNotEmpty()
                                ) {
                                    if (isLoading) CircularProgressIndicator(modifier = Modifier.size(18.dp), color = Color.White)
                                    else Text("Verify")
                                }
                            }
                        }
                    }
                )
            )

            is AuthFlowStage.RecoveryCodes -> SurfaceScreen(
                title = "Store these somewhere safe",
                eyebrow = "Save your recovery codes",
                content = listOf(
                    {
                        SurfaceCard {
                            Column(verticalArrangement = Arrangement.spacedBy(14.dp)) {
                                Text(
                                    "Each code works once and can sign you in if you lose access to your authenticator app.",
                                    color = SurfaceTheme.muted,
                                    fontSize = 13.sp
                                )
                                LazyVerticalGrid(columns = GridCells.Fixed(2), modifier = Modifier.height(260.dp)) {
                                    items(current.codes) { recoveryCode ->
                                        Text(
                                            recoveryCode,
                                            fontFamily = androidx.compose.ui.text.font.FontFamily.Monospace,
                                            fontWeight = FontWeight.Medium,
                                            modifier = Modifier.fillMaxWidth().height(36.dp)
                                        )
                                    }
                                }
                                Button(
                                    onClick = {
                                        sessionStore.token = pendingSessionToken
                                        pendingAccount?.let {
                                            sessionStore.accountEmail = it.email
                                            sessionStore.accountName = it.name
                                        }
                                        onAuthenticated()
                                    },
                                    modifier = Modifier.fillMaxWidth(),
                                    colors = ButtonDefaults.buttonColors(containerColor = SurfaceTheme.accent)
                                ) { Text("I've saved these codes, continue") }
                            }
                        }
                    }
                )
            )
        }
    }
}

private fun generateQrBitmap(contents: String): Bitmap? {
    return try {
        val size = 400
        val matrix = QRCodeWriter().encode(contents, BarcodeFormat.QR_CODE, size, size)
        val bitmap = Bitmap.createBitmap(size, size, Bitmap.Config.RGB_565)
        for (x in 0 until size) {
            for (y in 0 until size) {
                bitmap.setPixel(x, y, if (matrix[x, y]) android.graphics.Color.BLACK else android.graphics.Color.WHITE)
            }
        }
        bitmap
    } catch (error: Exception) {
        null
    }
}
