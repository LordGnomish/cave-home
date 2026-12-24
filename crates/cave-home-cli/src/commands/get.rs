// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 cave-home contributors
//
//! cavehomectl get — read cluster resources from the running apiserver.
//!
//! The analogue of `kubectl get nodes` / `kubectl get pods`. This talks to the
//! unified binary's in-process apiserver (default `127.0.0.1:6443`) over a tiny
//! std HTTP/1.1 client — no async runtime, no TLS yet (the apiserver serves
//! plain HTTP; TLS on `:6443` is a follow-up). It prints the resource names so
//! an operator can confirm the home is up:
//!
//! ```text
//! $ cavehomectl get nodes
//! NAME
//! cave-home
//! ```

use std::fmt::Write as _;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use clap::{Arg, ArgMatches, Command};
use serde_json::Value;

/// Where the apiserver listens by default (the K3s port).
const DEFAULT_SERVER: &str = "127.0.0.1:6443";

#[must_use]
pub fn cmd() -> Command {
    Command::new("get")
        .about("Show cluster resources (nodes, pods) from the apiserver")
        .arg(
            Arg::new("server")
                .long("server")
                .global(true)
                .help("apiserver address as host:port")
                .default_value(DEFAULT_SERVER),
        )
        .subcommand(Command::new("nodes").about("List the machines that make up your home"))
        .subcommand(Command::new("pods").about("List the running workloads"))
}

pub fn run(matches: &ArgMatches, verbose: bool) -> i32 {
    let server = matches
        .get_one::<String>("server")
        .map_or(DEFAULT_SERVER, String::as_str);
    let (kind, path) = match matches.subcommand() {
        Some(("nodes", _)) => ("nodes", "/api/v1/nodes"),
        Some(("pods", _)) => ("pods", "/api/v1/pods"),
        _ => {
            eprintln!("Usage: cavehomectl get <nodes|pods>");
            return 2;
        }
    };
    match fetch(server, path) {
        Ok(response) if !is_success(&response) => {
            let why = extract_reason(&response);
            let why = why.as_deref().unwrap_or("it gave no reason");
            eprintln!(
                "cavehomectl: your home at {server} did not answer that: {}",
                harmless(why)
            );
            1
        }
        Ok(response) => {
            let Some(names) = extract_names(extract_body(&response)) else {
                eprintln!("cavehomectl: what your home at {server} has answered is no list");
                return 1;
            };
            print!("{}", render(kind, &names, verbose));
            0
        }
        Err(e) => {
            eprintln!("cavehomectl: cannot reach your home at {server}: {e}");
            eprintln!("Is it running? Start it with `cave-home server`.");
            1
        }
    }
}

/// Build the raw HTTP/1.1 GET request for `path` against `host`.
#[must_use]
fn build_request(host: &str, path: &str) -> String {
    format!(
        "GET {path} HTTP/1.1\r\nHost: {host}\r\nAccept: application/json\r\nConnection: close\r\n\r\n"
    )
}

/// Open a connection, send the GET, and return the full response text.
fn fetch(server: &str, path: &str) -> Result<String, String> {
    let mut stream = TcpStream::connect(server).map_err(|e| e.to_string())?;
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .map_err(|e| e.to_string())?;
    stream
        .set_write_timeout(Some(Duration::from_secs(5)))
        .map_err(|e| e.to_string())?;
    stream
        .write_all(build_request(server, path).as_bytes())
        .map_err(|e| e.to_string())?;
    let mut buf = String::new();
    stream.read_to_string(&mut buf).map_err(|e| e.to_string())?;
    Ok(buf)
}

/// Whether the first line of an HTTP response says that all went well: its
/// second word is 200 or another code below 300.
#[must_use]
fn is_success(response: &str) -> bool {
    let code = response.split(' ').nth(1);
    code.is_some_and(|code| code.len() == 3 && code.starts_with('2'))
}

/// The sentence of a failure, if there is one: all of the body when it is plain
/// text, and `"message":"…"` when it is an object.
#[must_use]
fn extract_reason(response: &str) -> Option<String> {
    let (head, body) = response.split_once("\r\n\r\n")?;
    let head = head.to_ascii_lowercase();
    if head.contains("\r\ncontent-type: text/plain") {
        return Some(body.trim().to_owned()).filter(|sentence| !sentence.is_empty());
    }
    let (_, rest) = body.split_once("\"message\":\"")?;
    let mut message = String::new();
    let mut letters = rest.chars();
    loop {
        match letters.next()? {
            '"' => return Some(message),
            '\\' => message.push(letters.next()?),
            letter => message.push(letter),
        }
    }
}

/// The body of an HTTP response (everything after the blank line).
#[must_use]
fn extract_body(response: &str) -> &str {
    response
        .split_once("\r\n\r\n")
        .map_or("", |(_head, body)| body)
}

/// The `metadata.name` of every object in the body of a list, `None` if it is no
/// list, or not all of it.
#[must_use]
fn extract_names(body: &str) -> Option<Vec<String>> {
    let list: Value = serde_json::from_str(body).ok()?;
    let items = list.get("items")?.as_array()?.iter();
    let names = items.map(|item| item.pointer("/metadata/name")?.as_str().map(str::to_owned));
    names.collect()
}

/// `text` for a terminal: what it would carry out, or what changes the order of
/// the letters, is written as `\u{1b}`.
#[must_use]
fn harmless(text: &str) -> String {
    let is_carried_out = |c: char| {
        c.is_control()
            || matches!(c, '\u{200e}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    };
    let mut shown = String::new();
    for c in text.chars() {
        if is_carried_out(c) {
            shown.extend(c.escape_unicode());
        } else {
            shown.push(c);
        }
    }
    shown
}

/// Render the resource names as a simple table (kubectl-style).
#[must_use]
fn render(kind: &str, names: &[String], verbose: bool) -> String {
    if names.is_empty() {
        return format!("No {kind} found.\n");
    }
    let mut out = String::from("NAME\n");
    for name in names {
        out.push_str(&harmless(name));
        out.push('\n');
    }
    if verbose {
        let _ = writeln!(out, "({} {kind})", names.len());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_targets_the_path_and_host() {
        let req = build_request("127.0.0.1:6443", "/api/v1/nodes");
        assert!(req.starts_with("GET /api/v1/nodes HTTP/1.1\r\n"), "{req}");
        assert!(req.contains("Host: 127.0.0.1:6443\r\n"));
        assert!(req.contains("Connection: close\r\n"));
    }

    #[test]
    fn body_is_split_from_the_head() {
        let resp = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{\"items\":[]}";
        assert_eq!(extract_body(resp), "{\"items\":[]}");
    }

    #[test]
    fn a_refusal_is_told_from_a_list() {
        assert!(is_success("HTTP/1.1 200 OK\r\n\r\n{}"));
        for refusal in [
            "HTTP/1.1 403 Forbidden\r\n\r\n{}",
            "HTTP/1.1 500 Internal Server Error\r\n\r\n",
            "",
            "nothing 2",
        ] {
            assert!(!is_success(refusal), "{refusal:?}");
        }
    }

    #[test]
    fn the_sentence_of_a_refusal_is_found() {
        let object = r#"{"code":429,"kind":"Status","message":"use \"this\" instead","reason":""}"#;
        let (object_head, text_head) = (
            "HTTP/1.1 429 Too Many Requests\r\nContent-Type: application/json\r\n\r\n",
            "HTTP/1.1 403 Forbidden\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n",
        );
        for refusal in [
            format!("{object_head}{object}"),
            format!("{text_head}use \"this\" instead\n"),
        ] {
            let reason = extract_reason(&refusal);
            assert_eq!(reason.as_deref(), Some("use \"this\" instead"), "{refusal}");
        }
        for without in [
            String::new(),
            object_head.to_owned(),
            text_head.to_owned(),
            format!("{object_head}{{}}"),
            format!("{object_head}{{\"message\":\"no end"),
        ] {
            assert_eq!(extract_reason(&without), None, "{without}");
        }
    }

    #[test]
    fn extracts_node_name_from_a_nodelist() {
        let body = r#"{"apiVersion":"v1","items":[{"kind":"Node","metadata":{"name":"cave-home","uid":"uid-1"},"status":{"addresses":[{"address":"10.0.0.5","type":"InternalIP"}],"conditions":[{"type":"Ready"}]}}],"kind":"NodeList"}"#;
        assert_eq!(extract_names(body), Some(vec!["cave-home".to_string()]));
    }

    #[test]
    fn empty_list_yields_no_names() {
        let body = r#"{"apiVersion":"v1","items":[],"kind":"PodList"}"#;
        assert_eq!(extract_names(body), Some(Vec::<String>::new()));
    }

    /// Its containers, its volumes and its labels have names as well.
    #[test]
    fn a_pod_has_one_name() {
        let body = r#"{"apiVersion":"v1","items":[
            {"metadata":{"labels":{"name":"label"},"name":"web","namespace":"default"},
             "spec":{"containers":[{"image":"x","name":"c"}],"volumes":[{"name":"v"}]},
             "status":{"containerStatuses":[{"name":"c"}]}},
            {"metadata":{"name":"a \"b\""}}
        ],"kind":"PodList"}"#;
        let names = ["web", "a \"b\""].map(str::to_owned);
        assert_eq!(extract_names(body), Some(names.to_vec()));
    }

    /// Half of an answer is no empty list.
    #[test]
    fn what_is_no_list_has_no_names() {
        for body in [
            "",
            "ok",
            "{}",
            r#"{"items":[{"metadata":{"name":"web"}}"#,
            r#"{"items":[{"metadata":{}}]}"#,
            r#"{"items":"web"}"#,
        ] {
            assert_eq!(extract_names(body), None, "{body}");
        }
    }

    #[test]
    fn render_lists_names_with_header() {
        let out = render("nodes", &["cave-home".to_string()], false);
        assert!(out.starts_with("NAME\n"), "{out}");
        assert!(out.contains("cave-home"), "{out}");
    }

    #[test]
    fn render_empty_is_friendly() {
        assert_eq!(render("pods", &[], false), "No pods found.\n");
    }

    #[test]
    fn cmd_exposes_nodes_and_pods() {
        let names: Vec<_> = cmd()
            .get_subcommands()
            .map(|s| s.get_name().to_string())
            .collect();
        assert!(names.iter().any(|n| n == "nodes"));
        assert!(names.iter().any(|n| n == "pods"));
    }

    #[test]
    fn render_verbose_appends_the_count_line() {
        let names = ["cave-home".to_string(), "worker-2".to_string()];
        assert_eq!(
            render("nodes", &names, true),
            "NAME\ncave-home\nworker-2\n(2 nodes)\n"
        );
    }

    /// They could move the cursor or change the colours.
    #[test]
    fn what_a_terminal_would_carry_out_is_shown() {
        let names = ["a\u{1b}[31mb\r\u{9b}c\u{202e}d \u{fc}".to_owned()];
        let shown = "NAME\na\\u{1b}[31mb\\u{d}\\u{9b}c\\u{202e}d \u{fc}\n";
        assert_eq!(render("pods", &names, false), shown);
        assert_eq!(harmless("a\nb"), "a\\u{a}b");
    }
}
