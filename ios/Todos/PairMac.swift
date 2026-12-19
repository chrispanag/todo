import AVFoundation
import SwiftUI
import VisionKit

struct PairMac: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(\.scenePhase) private var phase
    @State private var scanning = false
    @State private var qr: String?
    @State private var code = ""
    @State private var error: String?
    @State private var saving = false
    @State private var paired = false
    var canRecover = false
    @State private var recovering = false
    @State private var checking = true

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(spacing: 18) {
                    Image(systemName: paired ? "checkmark.shield" : "macbook.and.iphone")
                        .font(.system(size: 48)).foregroundStyle(.tint)
                        .accessibilityHidden(true)
                    if checking {
                        ProgressView("Checking Keychain…")
                    } else if paired {
                        Text("Sync key saved").font(.title2.bold())
                        if recovering {
                            Text("Pairing verified. Use Sync Now to finish syncing.")
                        } else {
                            Text("The key is in Keychain. Pairing alone doesn’t transfer todos.")
                            if canRecover {
                                Button("Recover failed first sync") {
                                    recovering = true
                                    paired = false
                                }
                            }
                        }
                    } else if scanning {
                        Scanner { value in
                            scanning = false
                            if value?.hasPrefix("todos-pair-v1.") == true {
                                error = "Update Todos on your Mac and generate a new pairing code."
                            } else if let value, value.hasPrefix("todos-pair-v2."), value.utf8.count < 512 {
                                qr = value
                            } else {
                                error = "Couldn’t read a Todos pairing code. Try scanning again."
                            }
                        }
                        .frame(height: 300).clipShape(RoundedRectangle(cornerRadius: 18))
                        Text("Point the camera at the QR code on your Mac.")
                    } else if let qr {
                        Text("On your Mac, select Show Code. Enter the 12 characters below.")
                        SecureField("Pairing code", text: $code)
                            .keyboardType(.asciiCapable)
                            .textInputAutocapitalization(.characters)
                            .autocorrectionDisabled()
                            .textFieldStyle(.roundedBorder)
                            .disabled(saving)
                        Button(recovering ? "Verify with iCloud" : "Save Key") { save(qr) }
                            .buttonStyle(.borderedProminent)
                            .disabled(saving || code.filter { $0 != " " && $0 != "-" }.count != 12)
                        if saving { ProgressView() }
                        Button("Scan Again") { reset() }.disabled(saving)
                    } else {
                        Text("On your Mac, open Todos → Pair iPhone or iPad and generate a QR code.")
                        Text(recovering
                             ? "Scan a new invitation from the Mac that synced these lists. Verification reads your iCloud history and saves a separate key for this account. Your original key stays in Keychain."
                             : "Only pair with a Mac you trust. This saves a shared key in Keychain. Pairing alone doesn’t transfer todos.")
                            .foregroundStyle(.secondary)
                        Button("Scan QR Code") { Task { await scan() } }
                            .buttonStyle(.borderedProminent)
                    }
                    if let error { Text(error).foregroundStyle(.red) }
                }
                .multilineTextAlignment(.center)
                .padding(28)
            }
            .navigationTitle("Pair with Mac")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(paired ? "Done" : "Cancel") { dismiss() }.disabled(saving)
                }
            }
        }
        .interactiveDismissDisabled(saving)
        .task {
            let status = await Task.detached { todos_pair_status() }.value
            checking = false
            paired = status == 1
            if status < 0 { error = "Keychain unavailable. Unlock your device and try again." }
        }
        .onChange(of: phase) { _, value in
            if value == .background { reset() }
        }
    }

    private func reset() {
        code = ""
        qr = nil
        error = nil
        scanning = false
    }

    private func scan() async {
        reset()
        guard DataScannerViewController.isSupported else {
            error = "QR scanning requires a supported iPhone or iPad with a camera."
            return
        }
        guard await AVCaptureDevice.requestAccess(for: .video), DataScannerViewController.isAvailable else {
            error = "Camera unavailable. Allow camera access for Todos in Settings and try again."
            return
        }
        scanning = true
    }

    private func save(_ payload: String) {
        let input = code
        let repairPath = recovering ? TodoCommands.directory.path : nil
        saving = true
        error = nil
        Task {
            let failure = await Task.detached(priority: .userInitiated) { () -> String? in
                let result = if let repairPath {
                    todos_recover_pairing(repairPath, payload, input)
                } else {
                    todos_pair(payload, input)
                }
                guard let message = result else { return nil }
                defer { todos_free(message) }
                return String(cString: message)
            }.value
            saving = false
            code = ""
            error = failure
            paired = failure == nil
            if paired { qr = nil }
        }
    }
}

private struct Scanner: UIViewControllerRepresentable {
    let result: (String?) -> Void

    func makeCoordinator() -> Coordinator { Coordinator(result: result) }

    func makeUIViewController(context: Context) -> DataScannerViewController {
        let scanner = DataScannerViewController(
            recognizedDataTypes: [.barcode(symbologies: [.qr])],
            recognizesMultipleItems: false, isHighlightingEnabled: true
        )
        scanner.delegate = context.coordinator
        return scanner
    }

    func updateUIViewController(_ scanner: DataScannerViewController, context: Context) {
        guard !scanner.isScanning else { return }
        do { try scanner.startScanning() }
        catch { Task { @MainActor in result(nil) } }
    }

    static func dismantleUIViewController(_ scanner: DataScannerViewController, coordinator: Coordinator) {
        scanner.stopScanning()
        scanner.delegate = nil
    }

    @MainActor final class Coordinator: DataScannerViewControllerDelegate {
        let result: (String?) -> Void
        init(result: @escaping (String?) -> Void) { self.result = result }

        func dataScanner(_ scanner: DataScannerViewController, didAdd items: [RecognizedItem], allItems: [RecognizedItem]) {
            guard case .barcode(let barcode) = items.first else { return }
            scanner.stopScanning()
            result(barcode.payloadStringValue)
        }

        func dataScanner(_ scanner: DataScannerViewController, becameUnavailableWithError error: DataScannerViewController.ScanningUnavailable) {
            result(nil)
        }
    }
}
