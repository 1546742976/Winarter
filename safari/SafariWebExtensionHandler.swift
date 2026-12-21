import Foundation
import SafariServices
import CryptoKit

// The Safari extension never receives the general-purpose desktop RPC credential.
// It keeps its revocable website-only pairing in its private app sandbox.
struct WinarterChannel {
    let endpoint: URL
    let key: SymmetricKey
    init?(_ text: String) {
        let parts = text.split(separator: ".", maxSplits: 1)
        guard parts.count == 2, let port = UInt16(parts[0]), port >= 1024,
              let url = URL(string: "http://127.0.0.1:\(port)/safari"),
              let bytes = Data(base64Encoded: String(parts[1])), bytes.count == 32 else { return nil }
        endpoint = url
        key = SymmetricKey(data: bytes)
    }

    func send(_ message: [String: Any], done: @escaping ([String: Any]) -> Void) {
        let failure = ["error": "无法连接 Winarter，请启动桌面程序或重新配对。"]
        do {
            let payload: [String: Any] = ["time": Int(Date().timeIntervalSince1970), "message": message]
            let bytes = try JSONSerialization.data(withJSONObject: payload)
            let box = try AES.GCM.seal(bytes, using: key, authenticating: Data("Winarter Safari 1".utf8))
            guard let combined = box.combined else { done(failure); return }
            var request = URLRequest(url: endpoint, timeoutInterval: 15)
            request.httpMethod = "POST"
            request.setValue("application/octet-stream", forHTTPHeaderField: "Content-Type")
            request.httpBody = combined.base64EncodedData()
            let settings = URLSessionConfiguration.ephemeral
            settings.connectionProxyDictionary = [:]
            settings.httpShouldSetCookies = false
            let session = URLSession(configuration: settings)
            let challenge = combined.prefix(12)
            session.dataTask(with: request) { raw, response, _ in
                defer { session.finishTasksAndInvalidate() }
                guard let http = response as? HTTPURLResponse, http.statusCode == 200,
                      let raw = raw, raw.count < 2_000_000, let bytes = Data(base64Encoded: raw),
                      let sealed = try? AES.GCM.SealedBox(combined: bytes),
                      let data = try? AES.GCM.open(sealed, using: self.key, authenticating: challenge),
                      let reply = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any]
                else { done(failure); return }
                done(reply)
            }.resume()
        } catch { done(failure) }
    }
}

final class SafariWebExtensionHandler: NSObject, NSExtensionRequestHandling {
    func beginRequest(with context: NSExtensionContext) {
        let item = context.inputItems.first as? NSExtensionItem
        let field: String
        if #available(macOS 11.0, *) { field = SFExtensionMessageKey } else { field = "message" }
        func finish(_ value: [String: Any]) {
            let result = NSExtensionItem()
            result.userInfo = [field: value]
            context.completeRequest(returningItems: [result], completionHandler: nil)
        }
        guard let input = item?.userInfo?[field] as? [String: Any] else {
            finish(["error": "消息无效"]); return
        }
        let defaults = UserDefaults.standard
        let pairing = input["kind"] as? String == "pair"
        let code = pairing ? input["code"] as? String : defaults.string(forKey: "WinarterPairing")
        guard let code = code, let bridge = WinarterChannel(code) else {
            finish(["error": "请先在 Winarter 设置中生成 Safari 配对码。"]); return
        }
        bridge.send(pairing ? ["kind": "hello", "browser": "safari"] : input) { response in
            if pairing, response["ok"] as? Bool == true {
                defaults.set(code, forKey: "WinarterPairing")
            }
            finish(response)
        }
    }
}
