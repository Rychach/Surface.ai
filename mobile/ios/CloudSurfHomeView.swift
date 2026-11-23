import CoreImage.CIFilterBuiltins
import Security
import SwiftUI

struct CloudSurfLogo: View {
    let size: CGFloat
    let accent: Color

    var body: some View {
        ZStack {
            Circle().fill(Color.white.opacity(0.06)).frame(width: size, height: size)
            Circle().stroke(accent, lineWidth: size * 0.035).frame(width: size * 0.84, height: size * 0.84)
            Path { path in
                path.move(to: CGPoint(x: size * 0.2, y: size * 0.58))
                path.addCurve(to: CGPoint(x: size * 0.78, y: size * 0.48), control1: CGPoint(x: size * 0.36, y: size * 0.22), control2: CGPoint(x: size * 0.58, y: size * 0.78))
            }
            .stroke(accent, style: StrokeStyle(lineWidth: size * 0.075, lineCap: .round))
            Image(systemName: "motorcycle.fill").font(.system(size: size * 0.22, weight: .bold)).foregroundStyle(.white)
        }
        .shadow(color: accent.opacity(0.35), radius: size * 0.12)
        .accessibilityLabel("Surface logo")
    }
}

private enum AuthFlowStage: Equatable {
    case credentials
    case enrollMfa(pendingToken: String, secret: String, uri: String)
    case verifyLoginMfa(pendingToken: String)
    case showRecoveryCodes(codes: [String])
}

private enum AccountMode: String, CaseIterable {
    case signIn = "Sign in"
    case create = "Create account"
}

struct CloudSurfHomeView: View {
    let onAuthenticated: () -> Void

    @AppStorage("server_url") private var serverURL = "http://localhost:8787"
    @State private var mode: AccountMode = .create
    @State private var name = ""
    @State private var email = ""
    @State private var password = ""
    @State private var code = ""
    @State private var stage: AuthFlowStage = .credentials
    @State private var errorMessage = ""
    @State private var isLoading = false
    @State private var appeared = false
    @State private var pendingAccountEmail = ""
    @State private var pendingAccountName = ""
    @State private var pendingSessionToken = ""

    private let accent = SurfaceTheme.accent
    private let sessionStore = SessionTokenStore()

    private var client: AuthClient { AuthClient(baseURL: serverURL) }

    var body: some View {
        ZStack {
            SurfaceTheme.background.ignoresSafeArea()
            LinearGradient(colors: [SurfaceTheme.accent.opacity(0.22), .clear], startPoint: .topLeading, endPoint: .center).ignoresSafeArea()

            ScrollView(showsIndicators: false) {
                VStack(alignment: .leading, spacing: 20) {
                    header
                    switch stage {
                    case .credentials:
                        credentialsCard
                        serverCard
                    case .enrollMfa(_, let secret, let uri):
                        enrollmentCard(secret: secret, uri: uri)
                    case .verifyLoginMfa:
                        verifyCard(title: "Enter your 6-digit code", subtitle: "Open your authenticator app, or use a recovery code.")
                    case .showRecoveryCodes(let codes):
                        recoveryCodesCard(codes: codes)
                    }
                }
                .padding(.horizontal, 20)
                .padding(.top, 24)
                .opacity(appeared ? 1 : 0)
                .offset(y: appeared ? 0 : 12)
            }
        }
        .preferredColorScheme(.dark)
        .onAppear { withAnimation(.easeOut(duration: 0.4)) { appeared = true } }
    }

    private var header: some View {
        HStack {
            VStack(alignment: .leading, spacing: 6) {
                Text(stageEyebrow).font(.caption.weight(.bold)).tracking(2).foregroundStyle(accent)
                Text(stageTitle).font(.system(size: 30, weight: .bold, design: .rounded))
            }
            Spacer()
            CloudSurfLogo(size: 56, accent: accent)
        }
    }

    private var stageEyebrow: String {
        switch stage {
        case .credentials: return "SETUP"
        case .enrollMfa: return "TWO-FACTOR SETUP"
        case .verifyLoginMfa: return "TWO-FACTOR VERIFICATION"
        case .showRecoveryCodes: return "SAVE YOUR RECOVERY CODES"
        }
    }

    private var stageTitle: String {
        switch stage {
        case .credentials: return mode == .create ? "Create your rider account" : "Sign in to Surface"
        case .enrollMfa: return "Scan with your authenticator app"
        case .verifyLoginMfa: return "Confirm it's you"
        case .showRecoveryCodes: return "Store these somewhere safe"
        }
    }

    private var credentialsCard: some View {
        SurfaceCard {
            VStack(alignment: .leading, spacing: 16) {
                Picker("Account", selection: $mode) {
                    ForEach(AccountMode.allCases, id: \.self) { Text($0.rawValue).tag($0) }
                }
                .pickerStyle(.segmented)
                .tint(accent)

                if mode == .create {
                    labeledField("Your name", text: $name, icon: "person.fill", contentType: .name)
                }
                labeledField("Email address", text: $email, icon: "envelope.fill", contentType: .emailAddress, keyboard: .emailAddress)
                secureField("Password", text: $password, contentType: mode == .create ? .newPassword : .password)

                if !errorMessage.isEmpty {
                    Text(errorMessage).font(.footnote).foregroundStyle(.red)
                }

                Button(action: submitCredentials) {
                    HStack {
                        if isLoading { ProgressView().tint(.white) }
                        Text(mode == .create ? "Create account" : "Continue")
                        Spacer()
                        Image(systemName: "arrow.right")
                    }
                }
                .surfacePrimaryButton()
                .disabled(isLoading)
            }
        }
    }

    private var serverCard: some View {
        SurfaceCard {
            VStack(alignment: .leading, spacing: 8) {
                Text("HUD server").font(.caption.weight(.bold)).foregroundStyle(accent)
                TextField("http://192.168.4.20:8787", text: $serverURL)
                    .textFieldStyle(.roundedBorder)
                    .autocorrectionDisabled()
                    .textInputAutocapitalization(.never)
                Text("Two-factor codes are currently not required by this HUD server (temporarily disabled).")
                    .font(.caption)
                    .foregroundStyle(SurfaceTheme.muted)
            }
        }
    }

    private func enrollmentCard(secret: String, uri: String) -> some View {
        SurfaceCard {
            VStack(alignment: .leading, spacing: 14) {
                Text("Scan this QR code with Google Authenticator, Authy, or 1Password, then enter the 6-digit code it shows.")
                    .font(.subheadline)
                    .foregroundStyle(SurfaceTheme.muted)

                if let qrImage = Self.qrImage(from: uri) {
                    Image(uiImage: qrImage)
                        .resizable()
                        .interpolation(.none)
                        .frame(width: 200, height: 200)
                        .frame(maxWidth: .infinity)
                        .background(Color.white)
                        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                }

                VStack(alignment: .leading, spacing: 4) {
                    Text("Can't scan? Enter manually:").font(.caption).foregroundStyle(SurfaceTheme.muted)
                    Text(secret).font(.system(.footnote, design: .monospaced)).textSelection(.enabled)
                }

                codeField()

                if !errorMessage.isEmpty {
                    Text(errorMessage).font(.footnote).foregroundStyle(.red)
                }

                Button(action: submitEnrollmentCode) {
                    HStack {
                        if isLoading { ProgressView().tint(.white) }
                        Text("Verify and finish setup")
                    }
                }
                .surfacePrimaryButton()
                .disabled(isLoading || code.count != 6)
            }
        }
    }

    private func verifyCard(title: String, subtitle: String) -> some View {
        SurfaceCard {
            VStack(alignment: .leading, spacing: 14) {
                Text(title).font(.headline)
                Text(subtitle).font(.caption).foregroundStyle(SurfaceTheme.muted)
                codeField()

                if !errorMessage.isEmpty {
                    Text(errorMessage).font(.footnote).foregroundStyle(.red)
                }

                Button(action: submitLoginMfa) {
                    HStack {
                        if isLoading { ProgressView().tint(.white) }
                        Text("Verify")
                    }
                }
                .surfacePrimaryButton()
                .disabled(isLoading || code.isEmpty)
            }
        }
    }

    private func recoveryCodesCard(codes: [String]) -> some View {
        SurfaceCard {
            VStack(alignment: .leading, spacing: 14) {
                Text("Each code works once and can sign you in if you lose access to your authenticator app. Save them somewhere secure, such as a password manager.")
                    .font(.subheadline)
                    .foregroundStyle(SurfaceTheme.muted)

                LazyVGrid(columns: [GridItem(.flexible()), GridItem(.flexible())], spacing: 8) {
                    ForEach(codes, id: \.self) { recoveryCode in
                        Text(recoveryCode)
                            .font(.system(.footnote, design: .monospaced))
                            .frame(maxWidth: .infinity)
                            .padding(.vertical, 8)
                            .background(SurfaceTheme.elevated)
                            .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
                    }
                }

                Button("I've saved these codes, continue") {
                    sessionStore.save(pendingSessionToken)
                    UserDefaults.standard.set(pendingAccountEmail, forKey: "surface.account.email")
                    UserDefaults.standard.set(pendingAccountName, forKey: "surface.account.name")
                    onAuthenticated()
                }
                .surfacePrimaryButton()
            }
        }
    }

    private func labeledField(_ title: String, text: Binding<String>, icon: String, contentType: UITextContentType, keyboard: UIKeyboardType = .default) -> some View {
        HStack(spacing: 10) {
            Image(systemName: icon).foregroundStyle(.secondary).frame(width: 22)
            TextField(title, text: text).textContentType(contentType).textInputAutocapitalization(.never).keyboardType(keyboard)
        }
        .padding(.horizontal, 14)
        .frame(minHeight: SurfaceTheme.touchTarget)
        .background(SurfaceTheme.elevated)
        .clipShape(RoundedRectangle(cornerRadius: SurfaceTheme.smallCornerRadius, style: .continuous))
    }

    private func secureField(_ title: String, text: Binding<String>, contentType: UITextContentType) -> some View {
        HStack(spacing: 10) {
            Image(systemName: "lock.fill").foregroundStyle(.secondary).frame(width: 22)
            SecureField(title, text: text).textContentType(contentType)
        }
        .padding(.horizontal, 14)
        .frame(minHeight: SurfaceTheme.touchTarget)
        .background(SurfaceTheme.elevated)
        .clipShape(RoundedRectangle(cornerRadius: SurfaceTheme.smallCornerRadius, style: .continuous))
    }

    private func codeField() -> some View {
        HStack(spacing: 10) {
            Image(systemName: "number").foregroundStyle(.secondary).frame(width: 22)
            TextField("123456 or recovery code", text: $code)
                .keyboardType(.default)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
        }
        .padding(.horizontal, 14)
        .frame(minHeight: SurfaceTheme.touchTarget)
        .background(SurfaceTheme.elevated)
        .clipShape(RoundedRectangle(cornerRadius: SurfaceTheme.smallCornerRadius, style: .continuous))
    }

    private func submitCredentials() {
        errorMessage = ""
        isLoading = true
        Task {
            do {
                if mode == .create {
                    let response = try await client.register(name: name, email: email, password: password)
                    pendingAccountEmail = response.account.email
                    pendingAccountName = response.account.name
                    code = ""
                    if response.mfaRequired {
                        stage = .enrollMfa(pendingToken: response.pendingToken, secret: response.totpSecret, uri: response.totpUri)
                    } else {
                        // The HUD server isn't enforcing two-factor codes right
                        // now, so finish setup immediately instead of showing a
                        // QR/code screen the server won't actually require.
                        let completed = try await client.confirmEnrollment(pendingToken: response.pendingToken, code: "")
                        pendingSessionToken = completed.token
                        stage = .showRecoveryCodes(codes: completed.recoveryCodes)
                    }
                } else {
                    let response = try await client.login(email: email, password: password)
                    code = ""
                    if response.mfaRequired {
                        stage = .verifyLoginMfa(pendingToken: response.pendingToken)
                    } else {
                        let authResponse = try await client.verifyMfa(pendingToken: response.pendingToken, code: "")
                        sessionStore.save(authResponse.token)
                        UserDefaults.standard.set(authResponse.account.email, forKey: "surface.account.email")
                        UserDefaults.standard.set(authResponse.account.name, forKey: "surface.account.name")
                        onAuthenticated()
                    }
                }
            } catch {
                errorMessage = error.localizedDescription
            }
            isLoading = false
        }
    }

    private func submitEnrollmentCode() {
        guard case .enrollMfa(let pendingToken, _, _) = stage else { return }
        errorMessage = ""
        isLoading = true
        Task {
            do {
                let response = try await client.confirmEnrollment(pendingToken: pendingToken, code: code)
                pendingAccountEmail = response.account.email
                pendingAccountName = response.account.name
                pendingSessionToken = response.token
                stage = .showRecoveryCodes(codes: response.recoveryCodes)
            } catch {
                errorMessage = error.localizedDescription
            }
            isLoading = false
        }
    }

    private func submitLoginMfa() {
        guard case .verifyLoginMfa(let pendingToken) = stage else { return }
        errorMessage = ""
        isLoading = true
        Task {
            do {
                let response = try await client.verifyMfa(pendingToken: pendingToken, code: code)
                sessionStore.save(response.token)
                UserDefaults.standard.set(response.account.email, forKey: "surface.account.email")
                UserDefaults.standard.set(response.account.name, forKey: "surface.account.name")
                onAuthenticated()
            } catch {
                errorMessage = error.localizedDescription
            }
            isLoading = false
        }
    }

    private static func qrImage(from string: String) -> UIImage? {
        let context = CIContext()
        let filter = CIFilter.qrCodeGenerator()
        filter.message = Data(string.utf8)
        filter.correctionLevel = "M"
        guard let outputImage = filter.outputImage else { return nil }
        let scaled = outputImage.transformed(by: CGAffineTransform(scaleX: 8, y: 8))
        guard let cgImage = context.createCGImage(scaled, from: scaled.extent) else { return nil }
        return UIImage(cgImage: cgImage)
    }
}
