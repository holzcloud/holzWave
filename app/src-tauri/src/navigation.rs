// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only

//! Which addresses a window of the app may load. A window holds the app's own page and nothing else: the page has the
//! commands of the app, so whatever else is loaded into it would be a stranger in the same window. `lib.rs` asks this
//! for every navigation of every webview and denies every new window; `open_url` is the way out to a browser.
//!
//! The app page's address is the one Tauri gives it (`custom_scheme_url` of the wry runtime): `tauri://localhost` on
//! macOS, Linux and iOS, `http://tauri.localhost` on Windows and Android (`https` with `useHttpsScheme`). A
//! development build that was given a `devUrl` loads the page from there instead. The `holzfile` scheme of previews
//! is loaded as pictures and media, which are not navigations, so it is no page address.

use tauri::Url;

/// Whether `url` is an address of the app's own page, so that a window may navigate to it. `os` is
/// `std::env::consts::OS`, `https` the window configuration's `useHttpsScheme`, and `dev` the `devUrl` of a
/// development build (`None` in every other).
pub fn stays_in_app(url: &Url, os: &str, https: bool, dev: Option<&Url>) -> bool {
    let (scheme, host, port) = match dev {
        Some(dev) => (dev.scheme(), dev.host_str(), dev.port_or_known_default()),
        None if matches!(os, "windows" | "android") => {
            let (scheme, port) = if https { ("https", 443) } else { ("http", 80) };
            (scheme, Some("tauri.localhost"), Some(port))
        }
        None => ("tauri", Some("localhost"), None),
    };
    url.scheme() == scheme
        && url.host_str() == host
        && url.port_or_known_default() == port
        && url.username().is_empty()
        && url.password().is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(text: &str) -> Url {
        Url::parse(text).unwrap_or_else(|e| panic!("{text}: {e}"))
    }

    const OWN_SCHEME: [&str; 3] = ["macos", "linux", "ios"];
    const HTTP_HOST: [&str; 2] = ["windows", "android"];

    #[test]
    fn the_app_page_of_each_system_is_allowed() {
        for os in OWN_SCHEME {
            for page in [
                "tauri://localhost",
                "tauri://localhost/",
                "tauri://localhost/index.html",
                "tauri://localhost/index.html?x=1#device=2",
            ] {
                assert!(stays_in_app(&url(page), os, false, None), "{os}: {page}");
                // `useHttpsScheme` changes nothing where the scheme is the app's own.
                assert!(stays_in_app(&url(page), os, true, None), "{os}: {page}");
            }
        }
        for os in HTTP_HOST {
            for page in ["http://tauri.localhost", "http://tauri.localhost/", "http://tauri.localhost/index.html#x"] {
                assert!(stays_in_app(&url(page), os, false, None), "{os}: {page}");
            }
            assert!(stays_in_app(&url("https://tauri.localhost/"), os, true, None), "{os}");
        }
    }

    #[test]
    fn every_other_address_is_refused() {
        let others = [
            "http://example.com/",
            "https://example.com/index.html",
            "file:///etc/passwd",
            "data:text/html,<p>x</p>",
            "javascript:alert(1)",
            "about:blank",
            "blob:tauri://localhost/6f1c",
            "mailto:someone@example.com",
            "holzfile://localhost/6f1c",
            "http://holzfile.localhost/6f1c",
            "ipc://localhost/get_layout",
            "http://ipc.localhost/get_layout",
            // A look-alike host that only starts or ends like the app's.
            "tauri://localhost.example.com/",
            "tauri://example-localhost/",
            "tauri://localhost./",
            "tauri://tauri.localhost/",
            "http://tauri.localhost.example.com/",
            "http://example-tauri.localhost/",
            "http://sub.tauri.localhost/",
            "http://tauri.localhost./",
            "http://localhost/",
            "http://127.0.0.1/",
            // The app's host with a user part.
            "tauri://user@localhost/",
            "tauri://user:word@localhost/",
            "http://user@tauri.localhost/",
            "http://:word@tauri.localhost/",
            // The app's host with another port.
            "tauri://localhost:8080/",
            "http://tauri.localhost:8080/",
            "https://tauri.localhost:8443/",
        ];
        for os in OWN_SCHEME.into_iter().chain(HTTP_HOST) {
            for https in [false, true] {
                for other in others {
                    assert!(!stays_in_app(&url(other), os, https, None), "{os}, https {https}: {other}");
                }
            }
        }
    }

    #[test]
    fn the_address_of_another_system_or_of_the_other_scheme_is_refused() {
        for os in OWN_SCHEME {
            assert!(!stays_in_app(&url("http://tauri.localhost/"), os, false, None), "{os}");
            assert!(!stays_in_app(&url("https://tauri.localhost/"), os, true, None), "{os}");
        }
        for os in HTTP_HOST {
            assert!(!stays_in_app(&url("tauri://localhost/"), os, false, None), "{os}");
            // `*.localhost` over the scheme the webview does not serve goes to the network.
            assert!(!stays_in_app(&url("https://tauri.localhost/"), os, false, None), "{os}");
            assert!(!stays_in_app(&url("http://tauri.localhost/"), os, true, None), "{os}");
        }
    }

    #[test]
    fn a_development_address_takes_the_place_of_the_app_page() {
        let dev = url("http://127.0.0.1:1430/");
        for os in OWN_SCHEME.into_iter().chain(HTTP_HOST) {
            assert!(stays_in_app(&url("http://127.0.0.1:1430/index.html"), os, false, Some(&dev)), "{os}");
            for other in [
                "http://127.0.0.1:1431/",
                "http://127.0.0.1/",
                "https://127.0.0.1:1430/",
                "http://localhost:1430/",
                "http://user@127.0.0.1:1430/",
                "tauri://localhost/",
                "http://tauri.localhost/",
            ] {
                assert!(!stays_in_app(&url(other), os, false, Some(&dev)), "{os}: {other}");
            }
        }
    }
}
