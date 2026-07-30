//! The AI tool surface, checked as a contract rather than by reading it.
//!
//! Two things go wrong with a tool surface and neither shows up in a normal test run: a tool
//! is advertised that nothing implements, and a schema drifts from what the handler reads.
//! Both look, from the outside, exactly like the model hallucinating — and both stay hidden
//! until someone says the one sentence that reaches them.

use junod::api::ai;
use junod::proxy::ProxyRegistry;
use junod::runtime::Runtime;
use serde_json::Value;

fn runtime() -> Runtime {
    Runtime::new(ProxyRegistry::bundled().expect("bundled proxies load"))
}

/// Every tool the OpenAI listing advertises is reachable, and every tool in the registry is
/// listed. This is the property the old two-list arrangement could not state.
#[test]
fn every_advertised_tool_is_reachable() {
    let listed = ai::tools();
    let names: Vec<&str> = listed
        .as_array()
        .expect("tools() is an array")
        .iter()
        .map(|t| t["function"]["name"].as_str().expect("every tool is named"))
        .collect();

    assert_eq!(names.len(), ai::TOOLS.len(), "listing and registry disagree on size");

    for name in &names {
        assert!(ai::tool(name).is_some(), "`{name}` is advertised with nothing behind it");
    }
    for t in ai::TOOLS {
        assert!(names.contains(&t.name), "`{}` exists but is never advertised", t.name);
    }
}

#[test]
fn an_unknown_tool_is_refused_not_ignored() {
    let mut rt = runtime();
    let call = ai::ToolCall {
        name: "open_the_pod_bay_doors".into(),
        arguments: serde_json::json!({}),
    };
    let out = ai::execute(&mut rt, &call, None);
    assert!(ai::failed(&out), "an unknown tool must report an error: {out}");
}

/// Descriptions and schemas are prompt content on every single turn, so their shape is a
/// budget question, not a style one.
#[test]
fn every_tool_is_described_and_schemad() {
    for t in ai::TOOLS {
        assert!(!t.description.is_empty(), "`{}` has no description", t.name);

        let schema = (t.schema)();
        assert_eq!(
            schema["type"], "object",
            "`{}` must take an arguments object",
            t.name
        );
        assert!(
            schema.get("properties").is_some(),
            "`{}` has no properties block",
            t.name
        );

        // A `required` entry naming a parameter that does not exist is the drift that makes a
        // model produce a call the handler then rejects.
        if let Some(required) = schema.get("required").and_then(Value::as_array) {
            for r in required {
                let key = r.as_str().expect("required names are strings");
                assert!(
                    schema["properties"].get(key).is_some(),
                    "`{}` requires `{key}`, which it does not declare",
                    t.name
                );
            }
        }
    }
}

/// MCP and OpenAI are two renderings of one registry. If they ever stop agreeing, a client
/// gets a different house depending on which protocol it happened to speak.
#[test]
fn mcp_and_openai_listings_agree() {
    let openai = ai::tools();
    let mcp = ai::mcp_tools();

    let a = openai.as_array().unwrap();
    let b = mcp.as_array().unwrap();
    assert_eq!(a.len(), b.len());

    for (o, m) in a.iter().zip(b) {
        assert_eq!(o["function"]["name"], m["name"]);
        assert_eq!(o["function"]["description"], m["description"]);
        // The only difference between the two shapes is where the schema hangs.
        assert_eq!(o["function"]["parameters"], m["inputSchema"]);
    }
}

/// Handlers must answer even with nothing in them — a local model will call a tool with `{}`
/// long before it calls one correctly, and a panic there takes the API thread down.
#[test]
fn every_tool_survives_empty_arguments() {
    for t in ai::TOOLS {
        let mut rt = runtime();
        let call = ai::ToolCall {
            name: t.name.into(),
            arguments: serde_json::json!({}),
        };
        let out = ai::execute(&mut rt, &call, None);
        assert!(out.is_object(), "`{}` did not answer with an object", t.name);
    }
}

/// A missing argument has to come back as a refusal the model can read and retry, not as a
/// cheerful `ok` for something that never happened.
#[test]
fn a_command_with_no_device_is_refused() {
    let mut rt = runtime();
    let call = ai::ToolCall {
        name: "device_command".into(),
        arguments: serde_json::json!({ "command": "on" }),
    };
    let out = ai::execute(&mut rt, &call, None);
    assert!(ai::failed(&out), "expected a refusal, got {out}");
}
