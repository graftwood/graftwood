// Black-box contract test for the Overview page (WP8). It needs a production
// build (`pnpm build`) and runs with `node --test tests/wp8_contract.test.mjs`
// from apps/web. A stub server stands in for graftwood-server; `next start`
// serves the app against it and the test reads the rendered HTML.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import http from "node:http";
import { after, describe, it } from "node:test";

const NEXT_BIN = "node_modules/next/dist/bin/next";

/** Starts an HTTP stub; `handler` decides each response. Resolves to {server, port, seen}. */
function startStub(handler) {
  const seen = [];
  return new Promise((resolve) => {
    const server = http.createServer((req, res) => {
      seen.push({ method: req.method, url: req.url, accept: req.headers.accept });
      handler(req, res);
    });
    server.listen(0, "127.0.0.1", () =>
      resolve({ server, port: server.address().port, seen }),
    );
  });
}

function json(body, status = 200) {
  return (_req, res) => {
    res.writeHead(status, { "content-type": "application/json" });
    res.end(typeof body === "string" ? body : JSON.stringify(body));
  };
}

async function freePort() {
  const { server, port } = await startStub(() => {});
  await new Promise((done) => server.close(done));
  return port;
}

/** Starts `next start` against the given server URL; resolves to {child, base}. */
async function startApp(serverUrl) {
  const port = await freePort();
  const child = spawn(
    process.execPath,
    [NEXT_BIN, "start", "-p", String(port), "-H", "127.0.0.1"],
    { env: { ...process.env, GRAFTWOOD_SERVER_URL: serverUrl }, stdio: "pipe" },
  );
  const base = `http://127.0.0.1:${port}`;
  for (let attempt = 0; attempt < 100; attempt += 1) {
    try {
      await fetch(`${base}/icon.png`);
      return { child, base };
    } catch {
      await new Promise((wait) => setTimeout(wait, 100));
    }
  }
  child.kill();
  throw new Error("next start did not come up");
}

/** The visible text of the page: tags and comments dropped, spaces collapsed. */
async function pageText(base) {
  const html = await (await fetch(`${base}/`)).text();
  return html
    .replace(/<script[\s\S]*?<\/script>/g, " ")
    .replace(/<style[\s\S]*?<\/style>/g, " ")
    .replace(/<!--[\s\S]*?-->/g, "")
    .replace(/<[^>]+>/g, " ")
    .replace(/\s+/g, " ");
}

describe("Overview page", () => {
  const running = [];
  const track = (entry) => {
    running.push(entry);
    return entry;
  };
  after(async () => {
    for (const entry of running) {
      entry.child?.kill();
      if (entry.server) await new Promise((done) => entry.server.close(done));
    }
  });

  it("shows the server and protocol versions when the server answers", async () => {
    const stub = track(
      await startStub(json({ server_version: "9.8.7", protocol_version: [3, 4] })),
    );
    // A trailing slash in the configured URL must not double up.
    const app = track(await startApp(`http://127.0.0.1:${stub.port}///`));
    const text = await pageText(app.base);
    assert.match(text, /Overview/);
    assert.match(text, /Connected/);
    assert.match(text, /9\.8\.7/);
    assert.match(text, /Protocol version 3\.4/);
    assert.match(text, new RegExp(`http://127\\.0\\.0\\.1:${stub.port}(?!/)`));
    assert.ok(stub.seen.length >= 1);
    assert.equal(stub.seen[0].method, "GET");
    assert.equal(stub.seen[0].url, "/v1/version");
    assert.match(stub.seen[0].accept, /application\/json/);
  });

  it("reports an unreachable server with the reason", async () => {
    const port = await freePort();
    const app = track(await startApp(`http://127.0.0.1:${port}`));
    const text = await pageText(app.base);
    assert.match(text, /Unreachable/);
    assert.match(text, /Graftwood could not reach the server\./);
    assert.match(text, /GRAFTWOOD_SERVER_URL/);
    assert.match(text, /Reason\s+\S+/);
    assert.match(text, /ECONNREFUSED/);
  });

  it("reports the HTTP status of a failing server", async () => {
    const stub = track(await startStub(json({ error: "boom" }, 503)));
    const app = track(await startApp(`http://127.0.0.1:${stub.port}`));
    const text = await pageText(app.base);
    assert.match(text, /Unreachable/);
    assert.match(text, /server answered HTTP 503/);
  });

  it("rejects a body that is not a version response", async () => {
    for (const body of [
      '{"server_version":"","protocol_version":[1,0]}',
      '{"server_version":"1.0.0","protocol_version":[1]}',
      '{"server_version":"1.0.0","protocol_version":[1,-2]}',
      '{"server_version":"1.0.0","protocol_version":[1,"2"]}',
      "[]",
    ]) {
      const stub = track(await startStub(json(body)));
      const app = track(await startApp(`http://127.0.0.1:${stub.port}`));
      const text = await pageText(app.base);
      assert.match(text, /Unreachable/, body);
      assert.match(text, /server returned an unexpected \/v1\/version response/, body);
    }
  });

  it("gives up on a server that never answers", async () => {
    const stub = track(await startStub(() => {}));
    const app = track(await startApp(`http://127.0.0.1:${stub.port}`));
    const text = await pageText(app.base);
    assert.match(text, /Unreachable/);
    assert.match(text, /no response within 2000 ms/);
  });
});
