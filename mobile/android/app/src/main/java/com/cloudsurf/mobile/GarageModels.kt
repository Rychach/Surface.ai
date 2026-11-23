package com.cloudsurf.mobile

import android.content.Context
import android.content.SharedPreferences
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import java.util.UUID

@Serializable
data class GarageMotorcycle(
    val id: String = UUID.randomUUID().toString(),
    val make: String,
    val model: String,
    val year: Int
)

@Serializable
data class GarageHelmet(
    val id: String = UUID.randomUUID().toString(),
    val brand: String,
    val model: String
)

/** Mirrors the iOS `GarageStore`: motorcycles and helmets persisted locally. */
class GarageStore(context: Context) {
    private val prefs: SharedPreferences =
        context.getSharedPreferences("surface.garage", Context.MODE_PRIVATE)
    private val json = Json { ignoreUnknownKeys = true }

    var motorcycles: List<GarageMotorcycle> by mutableStateOf(load(VEHICLE_KEY))
    var helmets: List<GarageHelmet> by mutableStateOf(load(HELMET_KEY))

    fun addMotorcycle(make: String, model: String, year: Int): GarageMotorcycle {
        val item = GarageMotorcycle(make = make, model = model, year = year)
        motorcycles = motorcycles + item
        saveMotorcycles()
        return item
    }

    fun updateMotorcycle(motorcycle: GarageMotorcycle) {
        motorcycles = motorcycles.map { if (it.id == motorcycle.id) motorcycle else it }
        saveMotorcycles()
    }

    fun removeMotorcycle(motorcycle: GarageMotorcycle) {
        motorcycles = motorcycles.filterNot { it.id == motorcycle.id }
        saveMotorcycles()
    }

    fun addHelmet(brand: String, model: String): GarageHelmet {
        val item = GarageHelmet(brand = brand, model = model)
        helmets = helmets + item
        saveHelmets()
        return item
    }

    fun updateHelmet(helmet: GarageHelmet) {
        helmets = helmets.map { if (it.id == helmet.id) helmet else it }
        saveHelmets()
    }

    fun removeHelmet(helmet: GarageHelmet) {
        helmets = helmets.filterNot { it.id == helmet.id }
        saveHelmets()
    }

    private fun saveMotorcycles() {
        prefs.edit().putString(VEHICLE_KEY, json.encodeToString(motorcycles)).apply()
    }

    private fun saveHelmets() {
        prefs.edit().putString(HELMET_KEY, json.encodeToString(helmets)).apply()
    }

    private inline fun <reified T> load(key: String): List<T> {
        val raw = prefs.getString(key, null) ?: return emptyList()
        return try {
            json.decodeFromString(raw)
        } catch (error: Exception) {
            emptyList()
        }
    }

    companion object {
        private const val VEHICLE_KEY = "motorcycles"
        private const val HELMET_KEY = "helmets"
    }
}
