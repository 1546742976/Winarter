import Foundation

@main struct CheckChannel {
    static func main() {
        guard let code = readLine(), let client = WinarterChannel(code) else { exit(2) }
        client.send(["kind":"get","domain":"example.org","browser":"safari:ci"]) { reply in
            guard reply["site"] as? String == "example.org", reply["exe"] as? String == "Safari" else {
                fputs("Native Safari round trip failed\n", stderr)
                exit(3)
            }
            print("Swift extension and Rust worker communication passed")
            exit(0)
        }
        dispatchMain()
    }
}
