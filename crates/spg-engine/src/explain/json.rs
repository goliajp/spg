//! PostgreSQL's FORMAT JSON representation of the EXPLAIN plan tree.

use alloc::string::String;
use alloc::vec::Vec;

use super::{PlanNode, Prop, TargetMember, child_rel, json_string_lit, node_props};

pub(super) fn render_json_plan(node: &PlanNode, with_costs: bool) -> String {
    let mut out = String::from("[\n  {\n    \"Plan\": ");
    obj(node, with_costs, None, 4, &mut out);
    out.push_str("\n  }\n]");
    out
}

fn obj(node: &PlanNode, with_costs: bool, parent_rel: Option<&str>, ind: usize, out: &mut String) {
    let pad = " ".repeat(ind);
    let inner = " ".repeat(ind + 2);
    let members = node
        .merge_target
        .as_ref()
        .map_or(&[][..], |target| target.members.as_slice());
    out.push_str("{\n");
    let props = node_props(node, with_costs, parent_rel);
    render_props(&props, &inner, out);
    if !members.is_empty() {
        render_members(members, &inner, out);
    }
    if !node.children.is_empty() {
        render_children(node, with_costs, ind, &inner, out);
    }
    out.push('\n');
    out.push_str(&pad);
    out.push('}');
}

fn render_props(props: &[(String, Prop)], pad: &str, out: &mut String) {
    for (i, (k, v)) in props.iter().enumerate() {
        if i != 0 {
            out.push_str(",\n");
        }
        out.push_str(pad);
        out.push_str(&json_string_lit(k));
        out.push_str(": ");
        match v {
            Prop::Str(s) => out.push_str(&json_string_lit(s)),
            Prop::Bare(s) => out.push_str(s),
            Prop::List(items) => {
                let its: Vec<String> = items.iter().map(|s| json_string_lit(s)).collect();
                out.push_str(&alloc::format!("[{}]", its.join(", ")));
            }
        }
    }
}

fn render_members(members: &[TargetMember], pad: &str, out: &mut String) {
    out.push_str(",\n");
    out.push_str(pad);
    out.push_str("\"Target Tables\": [\n");
    for (i, member) in members.iter().enumerate() {
        if i != 0 {
            out.push_str(",\n");
        }
        out.push_str(&alloc::format!(
            "{pad}  {{\"Relation Name\": {}, \"Alias\": {}}}",
            json_string_lit(member.relation()),
            json_string_lit(&member.alias)
        ));
    }
    out.push('\n');
    out.push_str(pad);
    out.push(']');
}

fn render_children(node: &PlanNode, with_costs: bool, ind: usize, pad: &str, out: &mut String) {
    out.push_str(",\n");
    out.push_str(pad);
    out.push_str("\"Plans\": [\n");
    for (i, c) in node.children.iter().enumerate() {
        if i != 0 {
            out.push_str(",\n");
        }
        out.push_str(&" ".repeat(ind + 4));
        obj(c, with_costs, Some(child_rel(node, i)), ind + 4, out);
    }
    out.push('\n');
    out.push_str(pad);
    out.push(']');
}
