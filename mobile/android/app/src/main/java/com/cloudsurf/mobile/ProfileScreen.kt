package com.cloudsurf.mobile

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

@Composable
fun ProfileScreen(store: RiderProfileStore) {
    val emailValid = RiderProfileValidation.isValidEmail(store.profile.email)
    val phoneValid = RiderProfileValidation.isValidPhone(store.profile.phone)
    val emergencyPhoneValid = RiderProfileValidation.isValidPhone(store.profile.emergencyPhone)
    val canSave = emailValid && phoneValid && emergencyPhoneValid

    SurfaceScreen(title = "Rider Profile", eyebrow = "Keep your details current", content = listOf<@Composable () -> Unit>(
            {
                SurfaceCard {
                    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                        Text("Rider", color = SurfaceTheme.accentText, fontSize = 12.sp)
                        OutlinedTextField(
                            value = store.profile.name,
                            onValueChange = { store.profile = store.profile.copy(name = it) },
                            label = { Text("Name") },
                            modifier = Modifier.fillMaxWidth()
                        )
                        OutlinedTextField(
                            value = store.profile.phone,
                            onValueChange = { store.profile = store.profile.copy(phone = it) },
                            label = { Text("Phone number") },
                            isError = !phoneValid,
                            modifier = Modifier.fillMaxWidth()
                        )
                        if (!phoneValid) Text("Enter a valid phone number (at least 7 digits).", color = Color(0xFFFF5A5F), fontSize = 12.sp)
                        OutlinedTextField(
                            value = store.profile.email,
                            onValueChange = { store.profile = store.profile.copy(email = it) },
                            label = { Text("Email address") },
                            isError = !emailValid,
                            modifier = Modifier.fillMaxWidth()
                        )
                        if (!emailValid) Text("Enter a valid email address.", color = Color(0xFFFF5A5F), fontSize = 12.sp)
                    }
                }
            },
            {
                SurfaceCard {
                    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                        Text("Emergency contact", color = SurfaceTheme.accentText, fontSize = 12.sp)
                        OutlinedTextField(
                            value = store.profile.emergencyName,
                            onValueChange = { store.profile = store.profile.copy(emergencyName = it) },
                            label = { Text("Contact name") },
                            modifier = Modifier.fillMaxWidth()
                        )
                        OutlinedTextField(
                            value = store.profile.emergencyPhone,
                            onValueChange = { store.profile = store.profile.copy(emergencyPhone = it) },
                            label = { Text("Contact phone") },
                            isError = !emergencyPhoneValid,
                            modifier = Modifier.fillMaxWidth()
                        )
                        if (!emergencyPhoneValid) Text("Enter a valid phone number (at least 7 digits).", color = Color(0xFFFF5A5F), fontSize = 12.sp)
                    }
                }
            },
            {
                Text(
                    "Keep emergency information current. Surface does not automatically contact emergency services.",
                    color = SurfaceTheme.muted,
                    fontSize = 12.sp
                )
            },
            { MarieMemoryCard() },
            {
                Button(
                    onClick = { store.save() },
                    enabled = canSave,
                    modifier = Modifier.fillMaxWidth(),
                    colors = ButtonDefaults.buttonColors(containerColor = SurfaceTheme.accent)
                ) { Text("Save profile") }
            }
        )
    )
}
