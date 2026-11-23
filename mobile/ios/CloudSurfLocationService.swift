import CoreLocation
import Foundation

public struct CoyoteAlert: Codable {
    public let kind: String
    public let distanceM: Double
    public let speedLimitKmh: Double?
    public let confidence: Double
    enum CodingKeys: String, CodingKey { case kind; case distanceM = "distance_m"; case speedLimitKmh = "speed_limit_kmh"; case confidence }
}

public struct RoadContext: Codable {
    public let speedLimitKmh: Double?
    public let jurisdiction: String
    public let source: String
    enum CodingKeys: String, CodingKey { case speedLimitKmh = "speed_limit_kmh"; case jurisdiction; case source }
}

public struct GPSFix: Codable {
    public let latitude: Double
    public let longitude: Double
    public let speedKmh: Double
    public let accuracyM: Double
    public let ageSeconds: Double
    /// Compass heading in degrees (0 = north), when the device can report it.
    public let headingDeg: Double?
    enum CodingKeys: String, CodingKey { case latitude; case longitude; case speedKmh = "speed_kmh"; case accuracyM = "accuracy_m"; case ageSeconds = "age_seconds"; case headingDeg = "heading_deg" }
}

public struct SurfaceHazardObservation: Codable {
    public let material: String
    public let confidence: Double
    public let distanceM: Double
    public let sensorId: String
    public let timestampUnix: Int64
    enum CodingKeys: String, CodingKey { case material; case confidence; case distanceM = "distance_m"; case sensorId = "sensor_id"; case timestampUnix = "timestamp_unix" }
}

public enum ApproachDirection: String, Codable { case rear, left, right }

/// A reading from a rear or blind-spot proximity sensor (for example, a
/// motorcycle-mounted radar unit). Surface does not assume this hardware
/// exists; this type is ready for when such a sensor is connected.
public struct ProximityThreatObservation: Codable {
    public let direction: ApproachDirection
    public let distanceM: Double
    public let closingSpeedKmh: Double
    public let confidence: Double
    public let sensorId: String
    public let timestampUnix: Int64
    enum CodingKeys: String, CodingKey { case direction; case distanceM = "distance_m"; case closingSpeedKmh = "closing_speed_kmh"; case confidence; case sensorId = "sensor_id"; case timestampUnix = "timestamp_unix" }
}

public struct HudTelemetry: Codable {
    public let timestampUnix: Int64
    public let gps: GPSFix
    public let road: RoadContext
    public let navigationProvider: String
    public let surfaceObservation: SurfaceHazardObservation?
    public let proximityObservation: ProximityThreatObservation?
    public let coyote: CoyoteAlert?
    enum CodingKeys: String, CodingKey { case timestampUnix = "timestamp_unix"; case gps; case road; case navigationProvider = "navigation_provider"; case surfaceObservation = "surface_observation"; case proximityObservation = "proximity_observation"; case coyote }
}

public enum NavigationProvider: String, CaseIterable, Identifiable {
    case appleMaps = "apple_maps", googleMaps = "google_maps", waze = "waze", coyote = "coyote"
    public var id: String { rawValue }
    public var label: String { switch self { case .appleMaps: return "Apple Maps"; case .googleMaps: return "Google Maps"; case .waze: return "Waze"; case .coyote: return "Coyote" } }
}

public protocol CoyoteTelemetrySource: AnyObject { var latestAlert: CoyoteAlert? { get } }
public protocol AuthorizedCoyoteTelemetrySource: CoyoteTelemetrySource { func acceptAuthorizedUpdate(json: Data, providerSignature: Data) throws }
public protocol SurfaceSensorSource: AnyObject { var latestObservation: SurfaceHazardObservation? { get } }
public protocol ProximitySensorSource: AnyObject { var latestThreat: ProximityThreatObservation? { get } }

public final class CoyoteBridge: AuthorizedCoyoteTelemetrySource {
    public private(set) var latestAlert: CoyoteAlert?
    private let verify: (Data, Data) throws -> Bool
    public init(verify: @escaping (Data, Data) throws -> Bool) { self.verify = verify }
    public func acceptAuthorizedUpdate(json: Data, providerSignature: Data) throws {
        guard try verify(json, providerSignature) else { throw CoyoteBridgeError.invalidSignature }
        let alert = try JSONDecoder().decode(CoyoteAlert.self, from: json)
        guard alert.distanceM >= 0, alert.confidence >= 0, alert.confidence <= 1 else { throw CoyoteBridgeError.invalidPayload }
        latestAlert = alert
    }
    public func clear() { latestAlert = nil }
}

public enum CoyoteBridgeError: Error { case invalidSignature; case invalidPayload }

public final class CloudSurfLocationService: NSObject, CLLocationManagerDelegate {
    private let manager = CLLocationManager()
    private let serverURL: URL
    private let session: URLSession
    private let coyote: CoyoteTelemetrySource
    private let surfaceSensor: SurfaceSensorSource?
    private let proximitySensor: ProximitySensorSource?
    private let onTelemetry: ((HudTelemetry) -> Void)?
    private var speedLimitKmh: Double?
    private var jurisdiction = "unknown"
    private var navigationProvider = "apple_maps"

    public init(serverURL: URL, coyote: CoyoteTelemetrySource? = nil, surfaceSensor: SurfaceSensorSource? = nil, proximitySensor: ProximitySensorSource? = nil, onTelemetry: ((HudTelemetry) -> Void)? = nil) {
        self.serverURL = serverURL
        self.coyote = coyote ?? CoyoteBridge(verify: { _, _ in false })
        self.surfaceSensor = surfaceSensor
        self.proximitySensor = proximitySensor
        self.onTelemetry = onTelemetry
        self.session = URLSession(configuration: .ephemeral)

        super.init()
        manager.delegate = self
        manager.desiredAccuracy = kCLLocationAccuracyBest
        manager.distanceFilter = 5
        manager.activityType = .automotiveNavigation
    }
    public func start() { manager.requestWhenInUseAuthorization(); manager.startUpdatingLocation() }
    public func stop() { manager.stopUpdatingLocation() }
    public func updateRoad(speedLimitKmh: Double?, jurisdiction: String) { self.speedLimitKmh = speedLimitKmh; self.jurisdiction = jurisdiction }
    public func updateNavigationProvider(_ provider: NavigationProvider) { navigationProvider = provider.rawValue }
    public func locationManager(_ manager: CLLocationManager, didUpdateLocations locations: [CLLocation]) {
        guard let location = locations.last, location.horizontalAccuracy >= 0 else { return }
        let now = Date()
        let telemetry = HudTelemetry(
            timestampUnix: Int64(now.timeIntervalSince1970),
            gps: GPSFix(
                latitude: location.coordinate.latitude,
                longitude: location.coordinate.longitude,
                speedKmh: max(0, location.speed) * 3.6,
                accuracyM: location.horizontalAccuracy,
                ageSeconds: max(0, now.timeIntervalSince(location.timestamp)),
                headingDeg: location.course >= 0 ? location.course : nil
            ),
            road: RoadContext(speedLimitKmh: speedLimitKmh, jurisdiction: jurisdiction, source: "ios-road-law-provider"),
            navigationProvider: navigationProvider,
            surfaceObservation: surfaceSensor?.latestObservation,
            proximityObservation: proximitySensor?.latestThreat,
            coyote: coyote.latestAlert
        )
        onTelemetry?(telemetry)
        post(telemetry)
    }
    public func locationManager(_ manager: CLLocationManager, didFailWithError error: Error) { print("Surface location error: \(error.localizedDescription)") }
    private func post(_ telemetry: HudTelemetry) { var request = URLRequest(url: serverURL.appendingPathComponent("frame")); request.httpMethod = "POST"; request.setValue("application/json", forHTTPHeaderField: "Content-Type"); request.httpBody = try? JSONEncoder().encode(telemetry); session.dataTask(with: request).resume() }
}
