// SPDX-FileCopyrightText: 2026 holzcloud.ch
// SPDX-License-Identifier: GPL-3.0-only
// The guard that keeps a host's own failure text off the page (docs/design.md 6.37, "Raw host text is never shown"). The host, the
// core and the server word their errors for a developer, and an error can quote a path, a host name or a line of a person's own file;
// the page says a failure only by the sentences of its reason code (app/src/reasons.ts). This test reads the source of every
// `app/src/*.ts` and finds the forms that turn a caught failure into text:
//
//   String(e)              e.message  e?.message  e.stack  e.cause  e.toString()  JSON.stringify(e)
//   `...${e}...`           e + "..."  "..." + e
//
// for the names `e`, `err`, `error`, `failure`, `reason` and for the name every `catch (x)` and `.catch((x) => ...)` of the file binds.
// A comment and the text of a string are not code, so a form inside one is not a read. No file may have one. There is NO list of call
// sites that are let through: `reasons.ts` is the one reader by design (it reads the text of a failure once, to compare it with the
// sentences the host is known to say, and keeps nothing of it), and the test holds it to exactly one read, `failure.message`.
//
// What the guard does not cover, by name (not an exception: it never looks there):
//   - `console.error` in webgl.ts hands the console an error of the browser's graphics driver, which is no text of the host, the core
//     or the server; it passes the value as an argument and is no form above.
//   - the fault objects of the AI chat, the integration blocks and a refused link (`faultText`, `readFault`, `refusalSentence`, ...)
//     carry sentences that the host words for the page; they are read as `.text` of an object, which is no form above.
//
// The scanner is exported to nothing: it is built here and proved on inline samples, so that a change of it cannot weaken the guard
// without this file failing.
import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const SRC = fileURLToPath(new URL("../../src/", import.meta.url));

/** The one module that reads the text of a failure, and how many reads it has. Nothing else is allowed one. */
const READER = "reasons.ts";
const READS_OF_THE_READER = 1;
/** The names a failure has in the page, besides the one every `catch` binds. */
const FAILURE_NAMES = ["e", "err", "error", "failure", "reason"];

/**
 * `source` with every comment and the text of every string or template replaced by blanks, so that only code is left. The `${...}`
 * of a template is code and stays; the delimiters of a string stay, so `"" + e` is still a concatenation. Newlines are kept, so a
 * line number is the line of the original. A `/` that starts a regular expression is told from a division by what comes before it.
 */
export function codeOf(source) {
  let out = "";
  /** The open templates: the depth of braces inside each `${`. */
  const templates = [];
  let i = 0;
  let last = ""; // the last significant character of code, to tell a regular expression from a division
  const blank = (c) => (c === "\n" ? "\n" : " ");
  const REGEX_AFTER = new Set(["", "(", ",", "=", ":", "[", "!", "&", "|", "?", "{", "}", ";", "+", "-", "*", "%", "<", ">", "~", "^"]);
  const wordBefore = () => /(?:^|[^\w$])(return|typeof|case|throw|in|of|void|delete|await|yield)\s*$/.test(out);
  while (i < source.length) {
    const c = source[i];
    const next = source[i + 1];
    const inTemplateText = templates.length > 0 && templates[templates.length - 1] === -1;
    if (inTemplateText) {
      // text of a template: blanks until the closing backtick or a `${`
      if (c === "\\") {
        out += blank(c) + blank(next ?? "");
        i += 2;
      } else if (c === "`") {
        templates.pop();
        out += "`";
        last = "`";
        i++;
      } else if (c === "$" && next === "{") {
        templates[templates.length - 1] = 0; // inside an expression, no brace open yet
        out += "${";
        last = "{";
        i += 2;
      } else {
        out += blank(c);
        i++;
      }
      continue;
    }
    if (c === "/" && next === "/") {
      while (i < source.length && source[i] !== "\n") out += blank(source[i++]);
      continue;
    }
    if (c === "/" && next === "*") {
      out += "  ";
      i += 2;
      while (i < source.length && !(source[i] === "*" && source[i + 1] === "/")) out += blank(source[i++]);
      out += "  ";
      i += 2;
      continue;
    }
    if (c === '"' || c === "'") {
      out += c;
      i++;
      while (i < source.length && source[i] !== c && source[i] !== "\n") {
        if (source[i] === "\\") {
          out += " ";
          i++;
        }
        out += blank(source[i] ?? "");
        i++;
      }
      out += source[i] === c ? c : "";
      i++;
      last = c;
      continue;
    }
    if (c === "`") {
      templates.push(-1);
      out += "`";
      last = "`";
      i++;
      continue;
    }
    if (c === "/" && (REGEX_AFTER.has(last) || wordBefore())) {
      // a regular expression literal: up to the closing slash outside a class
      out += "/";
      i++;
      let inClass = false;
      while (i < source.length && source[i] !== "\n") {
        const d = source[i];
        if (d === "\\") {
          out += "  ";
          i += 2;
          continue;
        }
        if (d === "[") inClass = true;
        else if (d === "]") inClass = false;
        else if (d === "/" && !inClass) break;
        out += " ";
        i++;
      }
      out += "/";
      i++;
      while (i < source.length && /[a-z]/.test(source[i])) out += source[i++]; // the flags
      last = "/";
      continue;
    }
    if (templates.length > 0) {
      const top = templates.length - 1;
      if (c === "{") templates[top]++;
      else if (c === "}") {
        if (templates[top] === 0) {
          templates[top] = -1; // the expression ends: back in the text of the template
          out += "}";
          last = "}";
          i++;
          continue;
        }
        templates[top]--;
      }
    }
    out += c;
    if (!/\s/.test(c)) last = c;
    i++;
  }
  return out;
}

/** The names that stand for a failure in `code`: the fixed ones and every name a `catch` binds. */
function namesIn(code) {
  const names = new Set(FAILURE_NAMES);
  for (const m of code.matchAll(/\bcatch\s*\(\s*([A-Za-z_$][\w$]*)/g)) names.add(m[1]);
  for (const m of code.matchAll(/\.catch\(\s*(?:async\s*)?\(?\s*([A-Za-z_$][\w$]*)/g)) names.add(m[1]);
  for (const m of code.matchAll(/\.catch\(\s*(?:async\s*)?function\s*[\w$]*\s*\(\s*([A-Za-z_$][\w$]*)/g)) names.add(m[1]);
  return [...names];
}

/** Every place of `source` that turns a failure into text: `{ line, form, text }`, in the order of the file. */
export function findReads(source) {
  const code = codeOf(source);
  const alt = namesIn(code).join("|");
  const forms = [
    ["String(x)", new RegExp(`\\bString\\(\\s*(?:${alt})\\s*\\)`)],
    ["x.message", new RegExp(`(?<![\\w$.])(?:${alt})\\s*\\??\\.\\s*(?:message|stack|cause)\\b`)],
    ["x.toString()", new RegExp(`(?<![\\w$.])(?:${alt})\\s*\\??\\.\\s*toString\\s*\\(`)],
    ["JSON.stringify(x)", new RegExp(`\\bJSON\\.stringify\\(\\s*(?:${alt})\\s*[,)]`)],
    ["${x}", new RegExp(`\\$\\{\\s*(?:${alt})\\s*\\}`)],
    ["x + string", new RegExp(`(?<![\\w$.])(?:${alt})\\s*\\+\\s*["'\`]|["'\`]\\s*\\+\\s*(?:${alt})(?![\\w$])`)],
  ];
  const reads = [];
  const lines = code.split("\n");
  const original = source.split("\n");
  lines.forEach((line, i) => {
    for (const [form, re] of forms) {
      if (re.test(line)) reads.push({ line: i + 1, form, text: (original[i] ?? "").trim() });
    }
  });
  return reads;
}

const files = readdirSync(SRC).filter((name) => name.endsWith(".ts")).sort();
const reads = new Map(files.map((name) => [name, findReads(readFileSync(join(SRC, name), "utf8"))]));

test("the guard reads every app/src/*.ts and names the files this work moved", () => {
  assert.ok(files.length > 100, `the source files are found (${files.length})`);
  for (const name of [
    "reasons.ts", "hostshell.ts", "localnet.ts", "framegroup.ts", "dragdrop.ts", "blocks.ts", "sidebar.ts", "settings.ts",
    "settings-ui.ts", "sync.ts", "connections.ts", "connections-ui.ts", "serverstate.ts", "sessions-ui.ts", "sessionstate.ts",
    "serversignin.ts", "keybindings-ui.ts", "vaultstate.ts", "webtransport.ts", "webgl.ts",
  ]) {
    assert.ok(files.includes(name), `${name} is scanned`);
  }
});

test("no file but the reason module turns a failure into text, and there is no list of call sites that are let through", () => {
  const found = [...reads].filter(([name, list]) => name !== READER && list.length > 0);
  assert.deepEqual(
    found.map(([name, list]) => `${name}: ${list.map((r) => `${r.line} ${r.form}: ${r.text}`).join(" | ")}`),
    [],
    "a failure's own text is read outside the reason module (docs/design.md 6.37): draw it through reasonOf and showReason",
  );
});

test("the reason module is the one reader by design, with exactly one read: failure.message", () => {
  const own = reads.get(READER);
  assert.equal(own.length, READS_OF_THE_READER, JSON.stringify(own));
  assert.equal(own[0].form, "x.message");
  assert.match(own[0].text, /\bfailure\.message\b/);
});

// ---- the scanner itself, on inline samples ----------------------------------------------------------------------------------

const forms = (source) => findReads(source).map((r) => r.form);

test("the scanner finds each form in which a caught failure becomes text", () => {
  assert.deepEqual(forms("try { go(); } catch (e) { say(String(e)); }"), ["String(x)"]);
  assert.deepEqual(forms("try { go(); } catch (err) { say(err.message); }"), ["x.message"]);
  assert.deepEqual(forms("p.catch((failure) => say(failure?.message));"), ["x.message"]);
  assert.deepEqual(forms("catch (e) { say(e.stack); }"), ["x.message"]);
  assert.deepEqual(forms("catch (error) { say(error.toString()); }"), ["x.toString()"]);
  assert.deepEqual(forms("catch (e) { say(JSON.stringify(e)); }"), ["JSON.stringify(x)"]);
  assert.deepEqual(forms("catch (e) { say(`could not: ${e}`); }"), ["${x}"]);
  assert.deepEqual(forms("catch (e) { say(`could not: ${e.message}`); }"), ["x.message"]);
  assert.deepEqual(forms('catch (e) { say("could not: " + e); }'), ["x + string"]);
  assert.deepEqual(forms("catch (e) { say(e + ': failed'); }"), ["x + string"]);
  assert.deepEqual(forms("p.catch(async (reason) => { say(String(reason)); });"), ["String(x)"]);
  assert.deepEqual(forms("p.catch(why => say(why.message));"), ["x.message"], "a name that a catch binds counts");
  assert.deepEqual(forms("try {} catch (oops: unknown) { say(String(oops)); }"), ["String(x)"]);
  assert.deepEqual(forms("const text = typeof e === 'string' ? e : e instanceof Error ? e.message : '';"), ["x.message"]);
  assert.deepEqual(forms("call().catch(function (bad) { say(bad.toString()); });"), ["x.toString()"]);
});

test("the scanner reports the line of the read", () => {
  const list = findReads("const a = 1;\n\ntry {\n  go();\n} catch (e) {\n  say(String(e));\n}\n");
  assert.deepEqual(list.map((r) => r.line), [6]);
  assert.equal(list[0].text, "say(String(e));");
});

test("the scanner does not take a comment, a string or the use of a name that is no read for a read", () => {
  assert.deepEqual(forms("// say(String(e)); e.message\ncatch (e) { throw e; }"), []);
  assert.deepEqual(forms("/* catch (e) { say(e.message); } */ const a = 1;"), []);
  assert.deepEqual(forms('const help = "use String(e) or e.message";'), []);
  assert.deepEqual(forms("const help = 'e.message and ' + 'x';"), []);
  assert.deepEqual(forms("const help = `e.message ${count} and String(e)`;"), []);
  assert.deepEqual(forms("const re = /e\\.message|String\\(e\\)/; const q = /[\"'`]/.test(s);"), []);
  assert.deepEqual(forms("catch (e) { showReason(node, reasonOf(e)); }"), []);
  assert.deepEqual(forms('catch (e) { console.error("holzwave: unusable", e); }'), [], "a value passed on is no form; named in the header");
  assert.deepEqual(forms("catch (e) { if (e instanceof StepUpCancelled) return null; throw e; }"), []);
  assert.deepEqual(forms("catch (e) { const name = (e as { name?: unknown } | null)?.name; }"), []);
  assert.deepEqual(forms("function f(event) { return event.message; }"), [], "a name that is no failure's is not read");
  assert.deepEqual(forms("const a = e.key + 'x'; const b = event.error.message;"), [], "a member of another object is not the failure");
  assert.deepEqual(forms("const x = 1; const total = x.value + 1; const y = err2 + 1;"), []);
});

test("the scanner keeps reading after a string, a template, a regular expression and a division", () => {
  const source = [
    "const a = `plain ${x / 2} and ${nested(`inner ${y}`)} text`;",
    "const b = n / 2 / 3;",
    "const c = /ab+c/g.test(s) ? 'x' : \"y\";",
    "try { go(); } catch (e) { say(String(e)); }",
  ].join("\n");
  assert.deepEqual(findReads(source).map((r) => [r.line, r.form]), [[4, "String(x)"]]);
  assert.deepEqual(forms("const t = `a ${ `b ${e}` } c`;"), ["${x}"], "a template inside a template is still code");
  assert.deepEqual(forms("const t = `a ${ { k: 1 }.k } ${e.message}`;"), ["x.message"], "braces inside an expression do not end it early");
});

test("the code of a source keeps its lines, so a line number is the original's", () => {
  const source = "a\n/* two\nlines */\n`t\nu`\nb";
  assert.equal(codeOf(source).split("\n").length, source.split("\n").length);
});
