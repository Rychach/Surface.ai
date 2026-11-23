import Foundation

struct AccountPublic: Codable {
    let name: String
    let email: String
}

struct RegisterRequest: Codable {
    let name: String
    let email: String
    let password: String
}

struct RegisterResponse: Codable {
    let pendingToken: String
    let totpSecret: String
    let totpUri: String
    let account: AccountPublic
    let mfaRequired: Bool
    enum CodingKeys: String, CodingKey {
        case pendingToken = "pending_token"
        case totpSecret = "totp_secret"
        case totpUri = "totp_uri"
        case account
        case mfaRequired = "mfa_required"
    }
}

struct ConfirmEnrollmentRequest: Codable {
    let pendingToken: String
    let code: String
    enum CodingKeys: String, CodingKey { case pendingToken = "pending_token"; case code }
}

struct EnrollmentCompleteResponse: Codable {
    let token: String
    let account: AccountPublic
    let recoveryCodes: [String]
    enum CodingKeys: String, CodingKey { case token; case account; case recoveryCodes = "recovery_codes" }
}

struct LoginRequest: Codable {
    let email: String
    let password: String
}

struct LoginChallengeResponse: Codable {
    let pendingToken: String
    let mfaRequired: Bool
    enum CodingKeys: String, CodingKey { case pendingToken = "pending_token"; case mfaRequired = "mfa_required" }
}

struct VerifyMfaRequest: Codable {
    let pendingToken: String
    let code: String
    enum CodingKeys: String, CodingKey { case pendingToken = "pending_token"; case code }
}

struct AuthResponse: Codable {
    let token: String
    let account: AccountPublic
}

struct AuthErrorResponse: Codable {
    let error: String
}

enum AuthClientError: LocalizedError {
    case invalidServerURL
    case server(String)
    case transport(String)

    var errorDescription: String? {
        switch self {
        case .invalidServerURL: return "The HUD server URL is invalid."
        case .server(let message): return message
        case .transport(let message): return "Could not reach the server: \(message)"
        }
    }
}

/// Talks to the Rust backend's mandatory-MFA account endpoints.
struct AuthClient {
    let baseURL: String

    func register(name: String, email: String, password: String) async throws -> RegisterResponse {
        try await post(path: "/api/auth/register", body: RegisterRequest(name: name, email: email, password: password))
    }

    func confirmEnrollment(pendingToken: String, code: String) async throws -> EnrollmentCompleteResponse {
        try await post(path: "/api/auth/mfa/enroll/confirm", body: ConfirmEnrollmentRequest(pendingToken: pendingToken, code: code))
    }

    func login(email: String, password: String) async throws -> LoginChallengeResponse {
        try await post(path: "/api/auth/login", body: LoginRequest(email: email, password: password))
    }

    func verifyMfa(pendingToken: String, code: String) async throws -> AuthResponse {
        try await post(path: "/api/auth/mfa/verify", body: VerifyMfaRequest(pendingToken: pendingToken, code: code))
    }

    func logout(token: String) async {
        guard let url = URL(string: baseURL)?.appendingPathComponent("api/auth/logout") else { return }
        var request = URLRequest(url: url)
        request.httpMethod = "POST"
        request.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
        _ = try? await URLSession.shared.data(for: request)
    }

    private func post<Body: Encodable, Response: Decodable>(path: String, body: Body) async throws -> Response {
        guard let url = URL(string: baseURL)?.appendingPathComponent(String(path.dropFirst())) else {
            throw AuthClientError.invalidServerURL
        }
        var request = URLRequest(url: url)
        request.httpMethod = "POST"
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.httpBody = try JSONEncoder().encode(body)

        let (data, response): (Data, URLResponse)
        do {
            (data, response) = try await URLSession.shared.data(for: request)
        } catch {
            throw AuthClientError.transport(error.localizedDescription)
        }

        guard let httpResponse = response as? HTTPURLResponse else {
            throw AuthClientError.transport("No HTTP response")
        }
        guard (200...299).contains(httpResponse.statusCode) else {
            if let errorBody = try? JSONDecoder().decode(AuthErrorResponse.self, from: data) {
                throw AuthClientError.server(errorBody.error)
            }
            throw AuthClientError.server("Request failed with status \(httpResponse.statusCode).")
        }
        return try JSONDecoder().decode(Response.self, from: data)
    }
}
