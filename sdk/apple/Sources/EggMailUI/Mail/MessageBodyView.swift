import SwiftUI
import WebKit

#if os(iOS)
private typealias PlatformView = UIViewRepresentable
#else
private typealias PlatformView = NSViewRepresentable
#endif

enum MessagePage {
    static func html(body: String, showsRemoteImages: Bool, text: String, accent: String, hasOwnColors: Bool) -> String {
        let images = showsRemoteImages ? "data: https:" : "data:"
        let policy = "default-src 'none'; style-src 'unsafe-inline'; img-src \(images); base-uri 'none'; form-action 'none'"
        let colors = hasOwnColors ? "background:#fff;color:#1f1d19" : "color:\(text)"
        return """
            <!doctype html><html><head><meta charset="utf-8">
            <meta http-equiv="Content-Security-Policy" content="\(policy)">
            <meta name="viewport" content="width=device-width, initial-scale=1"><meta name="referrer" content="no-referrer">
            <style>:root{color-scheme:\(hasOwnColors ? "light" : "light dark")}body{margin:0;font:-apple-system-body;overflow-wrap:anywhere;\(colors)}
            a{color:\(accent)}img{max-width:100%;height:auto}pre{white-space:pre-wrap}table{max-width:100%}
            blockquote{margin:0 0 12px;padding-left:12px;border-left:3px solid #cfc8b8}</style></head><body>\(body)</body></html>
            """
    }

    static func hasOwnColors(_ html: String) -> Bool {
        html.range(of: #"(?:background(?:-color)?\s*[:=]|bgcolor\s*=)"#, options: [.regularExpression, .caseInsensitive]) != nil
    }

    static func hasRemoteImages(_ html: String) -> Bool {
        html.range(of: #"(?:src|background)\s*=\s*["']?https?:|url\(\s*["']?https?:"#, options: [.regularExpression, .caseInsensitive]) != nil
    }

    static func escaped(_ text: String) -> String {
        text.replacing("&", with: "&amp;").replacing("<", with: "&lt;").replacing(">", with: "&gt;")
    }
}

struct MessageBodyView: PlatformView {
    let page: String
    @Binding var height: CGFloat
    let openLink: (URL) -> Void

    func makeCoordinator() -> Reader { Reader(self) }

    @MainActor private func makeWebView(_ reader: Reader) -> WKWebView {
        let configuration = WKWebViewConfiguration()
        configuration.websiteDataStore = .nonPersistent()
        configuration.defaultWebpagePreferences.allowsContentJavaScript = false
        configuration.preferences.javaScriptCanOpenWindowsAutomatically = false
        configuration.dataDetectorTypes = []
        let view = WKWebView(frame: .zero, configuration: configuration)
        view.navigationDelegate = reader
        view.allowsLinkPreview = false
        return view
    }

    @MainActor private func show(in view: WKWebView, reader: Reader) {
        reader.shown = self
        guard reader.page != page else { return }
        reader.page = page
        view.loadHTMLString(page, baseURL: nil)
    }

    #if os(iOS)
    func makeUIView(context: Context) -> WKWebView {
        let view = makeWebView(context.coordinator)
        view.isOpaque = false
        view.backgroundColor = .clear
        view.scrollView.backgroundColor = .clear
        view.scrollView.isScrollEnabled = true
        view.scrollView.showsVerticalScrollIndicator = false
        context.coordinator.follow(view.scrollView)
        return view
    }

    func updateUIView(_ view: WKWebView, context: Context) { show(in: view, reader: context.coordinator) }
    #else
    func makeNSView(context: Context) -> WKWebView { makeWebView(context.coordinator) }

    func updateNSView(_ view: WKWebView, context: Context) { show(in: view, reader: context.coordinator) }
    #endif

    @MainActor
    final class Reader: NSObject, WKNavigationDelegate {
        fileprivate var shown: MessageBodyView
        fileprivate var page: String?
        private var observation: NSKeyValueObservation?

        fileprivate init(_ shown: MessageBodyView) {
            self.shown = shown
        }

        #if os(iOS)
        fileprivate func follow(_ scrollView: UIScrollView) {
            observation = scrollView.observe(\.contentSize) { [weak self] scrollView, _ in
                MainActor.assumeIsolated {
                    guard let self, abs(self.shown.height - scrollView.contentSize.height) > 1 else { return }
                    self.shown.height = scrollView.contentSize.height
                }
            }
        }
        #endif

        func webView(
            _ webView: WKWebView, decidePolicyFor action: WKNavigationAction,
            decisionHandler: @escaping @MainActor (WKNavigationActionPolicy) -> Void
        ) {
            if action.navigationType == .other, action.request.url?.absoluteString == "about:blank" {
                return decisionHandler(.allow)
            }
            decisionHandler(.cancel)
            if action.navigationType == .linkActivated, let url = action.request.url,
                ["https", "http", "mailto", "tel"].contains(url.scheme?.lowercased())
            {
                shown.openLink(url)
            }
        }
    }
}
