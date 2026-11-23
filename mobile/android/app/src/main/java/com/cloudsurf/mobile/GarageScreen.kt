package com.cloudsurf.mobile

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Delete
import androidx.compose.material.icons.filled.Edit
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.IconButton
import androidx.compose.material3.Icon
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

@Composable
fun GarageScreen(garage: GarageStore) {
    var showingAddMotorcycle by remember { mutableStateOf(false) }
    var showingAddHelmet by remember { mutableStateOf(false) }
    var editingMotorcycle by remember { mutableStateOf<GarageMotorcycle?>(null) }
    var editingHelmet by remember { mutableStateOf<GarageHelmet?>(null) }

    SurfaceScreen(title = "My Garage", eyebrow = "Your ride collection", content = listOf<@Composable () -> Unit>(
            {
                Text(
                    "Add motorcycles and helmets to make this garage yours.",
                    color = SurfaceTheme.muted,
                    fontSize = 14.sp
                )
            },
            {
                Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                    SurfacePrimaryButton(text = "Add motorcycle", icon = Icons.Filled.Add) { showingAddMotorcycle = true }
                }
            },
            {
                SurfaceSecondaryButton(text = "Add helmet") { showingAddHelmet = true }
            },
            {
                Text("MOTORCYCLES", color = SurfaceTheme.accentText, fontWeight = FontWeight.Bold, fontSize = 12.sp)
            },
            {
                if (garage.motorcycles.isEmpty()) {
                    SurfaceEmptyState("No motorcycles yet", "Add your motorcycle to personalize your ride dashboard.")
                } else {
                    Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                        garage.motorcycles.forEach { bike ->
                            MotorcycleRow(bike, onEdit = { editingMotorcycle = bike }, onRemove = { garage.removeMotorcycle(bike) })
                        }
                    }
                }
            },
            {
                Text("HELMETS", color = SurfaceTheme.accentText, fontWeight = FontWeight.Bold, fontSize = 12.sp)
            },
            {
                if (garage.helmets.isEmpty()) {
                    SurfaceEmptyState("No helmets yet", "Add a helmet to keep your gear organized.")
                } else {
                    Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                        garage.helmets.forEach { helmet ->
                            HelmetRow(helmet, onEdit = { editingHelmet = helmet }, onRemove = { garage.removeHelmet(helmet) })
                        }
                    }
                }
            }
        )
    )

    if (showingAddMotorcycle) {
        MotorcycleDialog(existing = null, onDismiss = { showingAddMotorcycle = false }) { make, model, year ->
            garage.addMotorcycle(make, model, year)
            showingAddMotorcycle = false
        }
    }
    editingMotorcycle?.let { bike ->
        MotorcycleDialog(existing = bike, onDismiss = { editingMotorcycle = null }) { make, model, year ->
            garage.updateMotorcycle(bike.copy(make = make, model = model, year = year))
            editingMotorcycle = null
        }
    }
    if (showingAddHelmet) {
        HelmetDialog(existing = null, onDismiss = { showingAddHelmet = false }) { brand, model ->
            garage.addHelmet(brand, model)
            showingAddHelmet = false
        }
    }
    editingHelmet?.let { helmet ->
        HelmetDialog(existing = helmet, onDismiss = { editingHelmet = null }) { brand, model ->
            garage.updateHelmet(helmet.copy(brand = brand, model = model))
            editingHelmet = null
        }
    }
}

@Composable
private fun MotorcycleRow(motorcycle: GarageMotorcycle, onEdit: () -> Unit, onRemove: () -> Unit) {
    SurfaceCard {
        Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
            Column {
                Text(motorcycle.make, color = SurfaceTheme.muted, fontSize = 12.sp)
                Text(motorcycle.model, color = Color.White, fontWeight = FontWeight.SemiBold, fontSize = 16.sp)
                Text(motorcycle.year.surfaceYear(), color = SurfaceTheme.muted, fontSize = 13.sp)
            }
            Row {
                IconButton(onClick = onEdit) { Icon(Icons.Filled.Edit, contentDescription = "Edit", tint = SurfaceTheme.information) }
                IconButton(onClick = onRemove) { Icon(Icons.Filled.Delete, contentDescription = "Remove", tint = SurfaceTheme.accent) }
            }
        }
    }
}

@Composable
private fun HelmetRow(helmet: GarageHelmet, onEdit: () -> Unit, onRemove: () -> Unit) {
    SurfaceCard {
        Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
            Column {
                Text(helmet.brand, color = SurfaceTheme.muted, fontSize = 12.sp)
                Text(helmet.model, color = Color.White, fontWeight = FontWeight.SemiBold, fontSize = 16.sp)
            }
            Row {
                IconButton(onClick = onEdit) { Icon(Icons.Filled.Edit, contentDescription = "Edit", tint = SurfaceTheme.information) }
                IconButton(onClick = onRemove) { Icon(Icons.Filled.Delete, contentDescription = "Remove", tint = SurfaceTheme.accent) }
            }
        }
    }
}

@Composable
private fun MotorcycleDialog(
    existing: GarageMotorcycle?,
    onDismiss: () -> Unit,
    onSave: (make: String, model: String, year: Int) -> Unit
) {
    var make by remember { mutableStateOf(existing?.make ?: "") }
    var model by remember { mutableStateOf(existing?.model ?: "") }
    var year by remember { mutableStateOf(existing?.year?.toString() ?: "2025") }

    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(if (existing == null) "Add motorcycle" else "Edit motorcycle") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                OutlinedTextField(value = make, onValueChange = { make = it }, label = { Text("Make") })
                OutlinedTextField(value = model, onValueChange = { model = it }, label = { Text("Model") })
                OutlinedTextField(value = year, onValueChange = { year = it }, label = { Text("Year") })
            }
        },
        confirmButton = {
            TextButton(
                enabled = make.isNotBlank() && model.isNotBlank() && year.toIntOrNull() != null,
                onClick = { onSave(make.trim(), model.trim(), year.toInt()) }
            ) { Text("Save") }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text("Cancel") } }
    )
}

@Composable
private fun HelmetDialog(
    existing: GarageHelmet?,
    onDismiss: () -> Unit,
    onSave: (brand: String, model: String) -> Unit
) {
    var brand by remember { mutableStateOf(existing?.brand ?: "") }
    var model by remember { mutableStateOf(existing?.model ?: "") }

    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(if (existing == null) "Add helmet" else "Edit helmet") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                OutlinedTextField(value = brand, onValueChange = { brand = it }, label = { Text("Brand") })
                OutlinedTextField(value = model, onValueChange = { model = it }, label = { Text("Model") })
            }
        },
        confirmButton = {
            TextButton(
                enabled = brand.isNotBlank() && model.isNotBlank(),
                onClick = { onSave(brand.trim(), model.trim()) }
            ) { Text("Save") }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text("Cancel") } }
    )
}
