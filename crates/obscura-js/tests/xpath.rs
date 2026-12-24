//! `document.evaluate` against the values headless Chromium returns for the same
//! document (issue #2039).

use obscura_dom::parse_html;
use obscura_js::runtime::ObscuraJsRuntime;

const HTML: &str = r#"<!DOCTYPE html><html><body><p id="p1">a</p><p id="p2">c</p><!--note-->
<div id="d1"><span id="s1">b</span><div id="d2"><span id="s2">x</span><span id="s3">y</span></div> tail
<svg id="g" viewBox="0 0 9 9"><circle id="c" r="8"/></svg></div>
<ul id="u1"><li id="l1" class="x" data-n="1"><a id="a1" href="/a">A1</a></li><li id="l2" class="x y" data-n="2"><a id="a2" href="/b"> A2 </a></li></ul>
<ul id="u2"><li id="l3" data-n="3">A3</li><li id="l4">A4</li></ul></body></html>"#;

// Nodes are listed by id, or by node name without one.
const NODE_SETS: &[(&str, &str)] = &[
    ("//p[1]", "p1"),
    ("//li[1]", "l1 l3"),
    ("(//li)[1]", "l1"),
    ("(//li)[last()]", "l4"),
    ("//li[last()]", "l2 l4"),
    ("//li[position()<2]", "l1 l3"),
    ("//p[last()][@id]", "p2"),
    ("//p[1.5]", ""),
    (r#"//p["x"]"#, "p1 p2"),
    (r#"//p[""]"#, ""),
    ("//*[self::p]", "p1 p2"),
    (r#"//*[text()="a"]"#, "p1"),
    (r#"//*[contains(text(),"zz")]"#, ""),
    (r#"//*["svg"="x"]"#, ""),
    (r#"//*[local-name()="svg"]"#, "g"),
    (r#"//*[name()="circle"]"#, "c"),
    ("//svg", ""),
    ("//P", "p1 p2"),
    ("//*[@viewBox]", "g"),
    ("//span/../..", "body d1"),
    ("//li/@data-n[.>1]", "l2@data-n l3@data-n"),
    ("//@href", "a1@href a2@href"),
    ("//a/@href/..", "a1 a2"),
    ("//comment()", "#comment"),
    ("//ul/li/text()", "#text #text"),
    ("//span[1]", "s1 s2"),
    ("//div//span", "s1 s2 s3"),
    ("//div/span", "s1 s2 s3"),
    ("//div//span[1]", "s1 s2"),
    ("//div[span]", "d1 d2"),
    ("//div[not(span)]", ""),
    ("//div/descendant::span[1]", "s1 s2"),
    (r#"//li[@class="x" or @data-n="3"]"#, "l1 l3"),
    (r#"//li[@class="x" and @data-n]"#, "l1"),
    ("//li[@data-n>=1 and @data-n<=2]", "l1 l2"),
    ("//li[@data-n!=1]", "l2 l3"),
    ("//li[not(@class)]", "l3 l4"),
    (r#"//li[contains(concat(" ",normalize-space(@class)," ")," y ")]"#, "l2"),
    (r#"//li[starts-with(@class,"x")]"#, "l1 l2"),
    (r#"//li[a[contains(@href,"b")]]"#, "l2"),
    (r#"//li[normalize-space()="A2"]"#, "l2"),
    ("//li[count(preceding-sibling::*)=1]", "l2 l4"),
    ("//ul[li=//a]", "u1"),
    (r#"//li["1"]"#, "l1 l2 l3 l4"),
    (r#"//li[number("1")]"#, "l1 l3"),
    ("//a/ancestor::*[1]", "l1 l2"),
    ("//a/ancestor-or-self::*[2]", "l1 l2"),
    ("//span/ancestor::div[1]", "d1 d2"),
    ("//span/parent::div", "d1 d2"),
    ("//li[2]/preceding-sibling::li", "l1 l3"),
    ("//li[1]/following-sibling::li", "l2 l4"),
    ("//ul/preceding::p", "p1 p2"),
    ("//ul/preceding::p[1]", "p2"),
    ("//p/following::li[1]", "l1"),
    ("(//li)[3]/preceding::li", "l1 l2"),
    ("//svg/descendant-or-self::*", ""),
    (r#"//*[@id="g"]/descendant-or-self::*"#, "g c"),
    ("//li | //p | //li", "p1 p2 l1 l2 l3 l4"),
    (r#"//@id[.="p1"] | //p/@id"#, "p1@id p2@id"),
    (r#"id("l4 p1")"#, "p1 l4"),
    ("//or", ""),
    ("//li[a]/@class", "l1@class l2@class"),
];

const VALUES: &[(&str, &str)] = &[
    ("local-name(//p)", "string p"),
    ("name(//p)", "string p"),
    ("name(//@viewBox)", "string viewBox"),
    ("name(//comment())", "string "),
    (r#"namespace-uri(//*[local-name()="svg"])"#, "string http://www.w3.org/2000/svg"),
    ("string(//li)", "string A1"),
    ("string(//zz)", "string "),
    ("count(//li)", "number 4"),
    ("count(//li)*2 - 1", "number 7"),
    ("sum(//li/@data-n)", "number 6"),
    ("7 div 2", "number 3.5"),
    ("-7 mod 3", "number -1"),
    ("- - 3", "number 3"),
    ("1 div 0", "number Infinity"),
    (r#""1"=1"#, "boolean true"),
    (r#"true()="x""#, "boolean true"),
    ("1<2", "boolean true"),
    ("2>1=1", "boolean true"),
    (r#"//li="A3""#, "boolean true"),
    ("//zz=//li", "boolean false"),
    ("//p = true()", "boolean true"),
    ("//p and //zz", "boolean false"),
    ("//p or //zz", "boolean true"),
    (r#"boolean("0")"#, "boolean true"),
    ("not(0)", "boolean true"),
    (r#"number(" 12 ")"#, "number 12"),
    (r#"number("1e3")"#, "number NaN"),
    ("string(1.50)", "string 1.5"),
    ("string(-0)", "string 0"),
    ("string(0 div 0)", "string NaN"),
    (r#"concat("a",1,true())"#, "string a1true"),
    (r#"substring("12345",1.5,2.6)"#, "string 234"),
    (r#"substring("12345",0,3)"#, "string 12"),
    (r#"substring("12345",-42,1 div 0)"#, "string 12345"),
    (r#"substring("12345",0 div 0)"#, "string "),
    (r#"substring-before("1999/04","/")"#, "string 1999"),
    (r#"substring-after("1999/04","/")"#, "string 04"),
    (r#"substring-after("a","x")"#, "string "),
    (r#"normalize-space("  a   b ")"#, "string a b"),
    (r#"translate("--aaa--","abc-","ABC")"#, "string AAA"),
    (r#"string-length("abc")"#, "number 3"),
    ("round(-1.5)", "number -1"),
    ("round(2.5)", "number 3"),
    ("ceiling(-1.5)", "number -1"),
    ("floor(-1.5)", "number -2"),
];

const ERRORS: &[(&str, &str)] = &[
    ("", "throws SyntaxError"),
    ("//", "throws SyntaxError"),
    ("//p[", "throws SyntaxError"),
    ("p]", "throws SyntaxError"),
    ("foo()", "throws SyntaxError"),
    ("count()", "throws SyntaxError"),
    ("count(1)", "throws SyntaxError"),
    ("1|2", "throws SyntaxError"),
    ("x:y", "throws NamespaceError"),
    ("//p[x:y]", "throws NamespaceError"),
    (r#""abc"#, "throws SyntaxError"),
    ("1 2", "throws SyntaxError"),
    (".[1]", "throws SyntaxError"),
    ("a::b", "throws SyntaxError"),
    ("not(1,2)", "throws SyntaxError"),
    ("(1)/p", "throws SyntaxError"),
];

const RUN: &str = r#"const kinds = ["", "number", "string", "boolean"];
const label = (n) => n.nodeType === 2 ? `${n.ownerElement.id}@${n.name}` : n.id || n.nodeName.toLowerCase();
const run = (expression) => {
  try {
    const natural = document.evaluate(expression, document, null, XPathResult.ANY_TYPE, null);
    if (natural.resultType < 4) return `${kinds[natural.resultType]} ${natural[kinds[natural.resultType] + "Value"]}`;
    const found = document.evaluate(expression, document, null, XPathResult.ORDERED_NODE_SNAPSHOT_TYPE, null);
    return Array.from({ length: found.snapshotLength }, (_, i) => label(found.snapshotItem(i))).join(" ");
  } catch (e) { return `throws ${e.name}`; }
};"#;

fn runtime(html: &str) -> ObscuraJsRuntime {
    let mut rt = ObscuraJsRuntime::new();
    rt.set_dom(parse_html(html));
    rt.set_url("https://example.com/");
    rt.run_page_init();
    rt
}

fn assert_matches_chromium(cases: &[(&str, &str)]) {
    let mut rt = runtime(HTML);
    let expressions: Vec<&str> = cases.iter().map(|(expression, _)| *expression).collect();
    let actual = rt
        .evaluate(&format!("(() => {{ {RUN} return {}.map(run); }})()", serde_json::json!(expressions)))
        .unwrap();
    let wrong: Vec<_> = cases.iter().zip(actual.as_array().unwrap())
        .filter(|((_, expected), actual)| *actual != expected)
        .map(|((expression, expected), actual)| format!("{expression}: expected {expected:?}, got {actual}"))
        .collect();
    assert!(wrong.is_empty(), "{} of {} differ\n{}", wrong.len(), cases.len(), wrong.join("\n"));
}

#[test]
fn node_sets_match_chromium() {
    assert_matches_chromium(NODE_SETS);
}

#[test]
fn values_match_chromium() {
    assert_matches_chromium(VALUES);
}

#[test]
fn invalid_expressions_throw_like_chromium() {
    assert_matches_chromium(ERRORS);
}

#[test]
fn context_nodes_resolvers_and_documents_match_chromium() {
    let mut rt = runtime(HTML);
    let result = rt.evaluate(r#"(() => {
      const list = (expression, context, resolver, doc = document) => {
        const found = doc.evaluate(expression, context, resolver, XPathResult.ORDERED_NODE_SNAPSHOT_TYPE, null);
        return Array.from({ length: found.snapshotLength }, (_, i) => found.snapshotItem(i).id || found.snapshotItem(i).nodeName).join(" ");
      };
      const byId = (id) => document.getElementById(id);
      const svg = (prefix) => prefix === "s" ? "http://www.w3.org/2000/svg" : null;
      const xml = document.implementation.createDocument(null, "r");
      const named = xml.createElementNS("urn:n", "n:a");
      named.id = "n";
      named.setAttributeNS("urn:n", "flag", "v");
      xml.documentElement.append(xml.createElementNS(null, "c"), named);
      const detached = document.createElement("div");
      detached.innerHTML = '<b id="b1"></b><b id="b2"></b>';
      return [
        list('../..//*[local-name()="svg"]', byId("s2"), null),
        list(".//span", byId("d2"), null),
        list("//span", byId("d2"), null),
        list("..", byId("p1").getAttributeNode("id"), null),
        list("following::span[1]", byId("s1").firstChild, null),
        list("//s:svg/s:circle", document, svg),
        list("//s:*", document, { lookupNamespaceURI: svg }),
        list("//n:a", xml, () => "urn:n", xml),
        list("//c", xml, null, xml),
        list("//a", xml, null, xml),
        list("/b", detached, null),
        list("self::*[@flag]", named, null, xml),
        list("self::*[@n:flag]", named, () => "urn:n", xml),
        list("//p[@ID='p1']", document, null),
      ];
    })()"#).unwrap();
    assert_eq!(result, serde_json::json!([
        "g", "s2 s3", "s1 s2 s3", "p1", "s2", "c", "g c", "n", "c", "", "b1 b2", "", "n", "p1",
    ]));
}

// DOMParser parses XML as HTML, so there is no Chromium value to compare with.
#[test]
fn parsed_xml_documents_can_be_queried() {
    let mut rt = runtime(HTML);
    let result = rt.evaluate(r#"(() => {
      const xml = new DOMParser().parseFromString('<r><item id="i1">a</item><item id="i2">b</item></r>', "application/xml");
      return [xml, xml.querySelector("r")].flatMap((context) => ["//item", "//r/item[2]", '//item[text()="a"]'].map((expression) => {
        const found = document.evaluate(expression, context, null, XPathResult.ORDERED_NODE_SNAPSHOT_TYPE, null);
        return Array.from({ length: found.snapshotLength }, (_, i) => found.snapshotItem(i).id).join(" ");
      }));
    })()"#).unwrap();
    assert_eq!(result, serde_json::json!(["i1 i2", "i2", "i1", "i1 i2", "i2", "i1"]));
}

#[test]
fn results_convert_to_the_requested_type() {
    let mut rt = runtime(HTML);
    let result = rt.evaluate(r#"(() => {
      const convert = (expression, type) => {
        try {
          const result = document.evaluate(expression, document, null, type, null);
          return [result.resultType, String(result[["numberValue", "stringValue", "booleanValue"][type - 1]])];
        } catch (e) { return e.name; }
      };
      return ["//li/@data-n", "'x'", "0"].map((expression) => [1, 2, 3, 7].map((type) => convert(expression, type)));
    })()"#).unwrap();
    assert_eq!(result, serde_json::json!([
        [[1, "1"], [2, "1"], [3, "true"], [7, "undefined"]],
        [[1, "NaN"], [2, "x"], [3, "true"], "TypeError"],
        [[1, "0"], [2, "0"], [3, "false"], "TypeError"],
    ]));
}
