import Foundation

/// A model pinned to one revision: every file it needs, with its size and SHA-256.
public struct ModelManifest: Sendable {
    public struct File: Sendable, Equatable {
        public let path: String
        public let bytes: Int64
        public let sha256: String
    }

    public let name: String
    public let directoryName: String
    public let baseURL: URL
    public let files: [File]

    public var totalBytes: Int64 { files.reduce(0) { $0 + $1.bytes } }
    public var host: String { baseURL.host() ?? baseURL.absoluteString }

    public func url(for file: File) -> URL {
        baseURL.appending(path: file.path, directoryHint: .notDirectory)
    }
}

extension ModelManifest {
    /// Parakeet TDT v3 compiled to CoreML, with the int8 per-channel `Encoder_v2`: the files and
    /// revision the desktop runs (ADR 0008). A test keeps this list equal to the desktop's.
    public static let parakeetTdtV3CoreML = ModelManifest(
        name: "Parakeet TDT v3",
        directoryName: "parakeet-tdt-v3-coreml",
        baseURL: URL(string: "https://huggingface.co/FluidInference/parakeet-tdt-0.6b-v3-coreml/resolve/7dd20fe6b1797d35f5e3307e8b1732d9a178edfe/")!,
        files: [
            .init(path: "Preprocessor.mlmodelc/coremldata.bin", bytes: 486, sha256: "dbde3f2300842c1fd51ef3ff948a0bcffe65ffd2dca10707f2509f32c1d65b1d"),
            .init(path: "Preprocessor.mlmodelc/model.mil", bytes: 28_181, sha256: "4b8518a956450fec57f06c2a21bdffc26973f7f1fa6842fb38fe917f896b6b93"),
            .init(path: "Preprocessor.mlmodelc/weights/weight.bin", bytes: 491_072, sha256: "129b76e3aeafa8afa3ea76d995b964b145fe83700d579f6ff42c4c38fa0968ea"),
            .init(path: "Encoder_v2.mlmodelc/coremldata.bin", bytes: 478, sha256: "70628bd4fd25fb554cc0cebc31356723930c885480132bf3ecd1b5dbe71dd0a2"),
            .init(path: "Encoder_v2.mlmodelc/model.mil", bytes: 1_002_653, sha256: "abc621390840dd064e6833dc098101706621e47e17119ead904f8c383211dd1d"),
            .init(path: "Encoder_v2.mlmodelc/weights/weight.bin", bytes: 594_211_328, sha256: "8d2c79e15a4545e08fe3a21fe741e42b8bf24329db81de8fdfacd92388ea5a66"),
            .init(path: "Decoder.mlmodelc/coremldata.bin", bytes: 554, sha256: "18647af085d87bd8f3121c8a9b4d4564c1ede038dab63d295b4e745cf2d7fb99"),
            .init(path: "Decoder.mlmodelc/model.mil", bytes: 13_110, sha256: "ef2a0a281695398a62fde86ac269c68f73d5b578d7ed3b31f2ba91a2d1ea1f35"),
            .init(path: "Decoder.mlmodelc/weights/weight.bin", bytes: 23_604_992, sha256: "48adf0f0d47c406c8253d4f7fef967436a39da14f5a65e66d5a4b407be355d41"),
            .init(path: "JointDecisionv3.mlmodelc/coremldata.bin", bytes: 521, sha256: "f5fc08b741400f0088492c9e839418b1e18522f19cba28d361dd030c5f398342"),
            .init(path: "JointDecisionv3.mlmodelc/model.mil", bytes: 11_775, sha256: "be60732943389a047175111a83f8839f3eb39d4803adafa828a0871b2f39818d"),
            .init(path: "JointDecisionv3.mlmodelc/weights/weight.bin", bytes: 12_642_764, sha256: "4e0e63d840032f7f07ddb1d64446051166281e5491bf22da8a945c41f6eedb3e"),
            .init(path: "parakeet_vocab.json", bytes: 151_122, sha256: "7ec60e05f1b24480736ec0eed40900f4626bce1fa9a60fd700ec7e2a59198735"),
        ]
    )
}
