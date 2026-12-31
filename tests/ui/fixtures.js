// Each test gets its own demo server and throwaway database.
const base = require('@playwright/test');
const { spawn } = require('child_process');
const fs = require('fs');
const net = require('net');
const os = require('os');
const path = require('path');

const exe = process.platform === 'win32' ? 'pos_server.exe' : 'pos_server';
const BIN = process.env.TILVO_SERVER_BIN || path.resolve(__dirname, '../../target/release', exe);

const freePort = () => new Promise((resolve) => {
  const s = net.createServer().listen(0, '127.0.0.1', () => {
    const { port } = s.address();
    s.close(() => resolve(port));
  });
});

exports.expect = base.expect;
exports.test = base.test.extend({
  appUrl: async ({}, use) => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'tilvo-ui-'));
    const port = await freePort();
    const server = spawn(BIN, ['--no-open'], {
      stdio: 'ignore',
      env: {
        ...process.env,
        POS_DB_PATH: path.join(dir, 'pos.db'),
        POS_PORT: String(port),
        POS_DISABLE_APP_LOCK: '1',
        POS_DISABLE_OS_REGISTER: '1',
      },
    });
    const url = `http://127.0.0.1:${port}/`;
    await base.expect.poll(
      () => fetch(url).then((r) => r.status).catch(() => 0),
      { timeout: 15000 },
    ).toBe(200);
    await use(url);
    server.kill();
    await new Promise((r) => (server.exitCode !== null ? r() : server.once('exit', r)));
    fs.rmSync(dir, { recursive: true, force: true });
  },
  // Chromium talking straight to pos_server intermittently gets no reply for
  // some requests, so the tests relay traffic through Playwright's HTTP client.
  // Scripts and styles come from frontend/ on disk.
  page: async ({ page }, use) => {
    await page.route('**/*', async (route) => {
      const name = new URL(route.request().url()).pathname.slice(1);
      if (/^((app|api|print|ui)\.js|styles\.css)$/.test(name)) {
        return route.fulfill({ path: path.resolve(__dirname, '../../frontend', name) });
      }
      try {
        const headers = { ...route.request().headers(), connection: 'close' };
        await route.fulfill({ response: await route.fetch({ headers, timeout: 4000, maxRetries: 1 }) });
      } catch {
        await route.abort().catch(() => {});
      }
    });
    await use(page);
  },
  login: async ({ page, appUrl }, use) => {
    await use(async (user = 'admin') => {
      await page.goto(appUrl);
      await page.fill('#login-username', user);
      await page.fill('#login-password', `${user}123`);
      await page.click('#login-submit');
      await base.expect(page.locator('#pos-product-grid [data-add-id]').first()).toBeVisible();
    });
  },
});
