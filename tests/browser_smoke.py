"""Launch from mihomo.test.mjs with WINARTER_BROWSER_TEST=1 on Windows.
A temporary Chromium profile forwards Native Messaging via a loopback test
adapter to the real stdio host, without editing any browser registry settings.
"""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import json
import os
import secrets
import shutil
import struct
import subprocess
import sys
import threading
import time
from playwright.sync_api import sync_playwright, expect, Error

ROOT = Path(__file__).resolve().parents[1]
HOST = ROOT / "src-tauri/target/debug/winarter.exe"
HOME = Path(os.environ["WINARTER_TEST_ROOT"])
ID = 'chrome-extension://glflgjjfphjaeglhlcogcigiamipdnek/'
PATH = '/' + secrets.token_hex(24)
PROXY, DIRECT = sys.argv[1:3]
REAL_HOST = os.environ.get("WINARTER_REAL_HOST") == "1"


class Bridge(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        if self.path != PATH or self.headers.get('Origin', ID.rstrip('/')) != ID.rstrip('/'):
            self.send_error(403)
            return
        n = int(self.headers['Content-Length'])
        assert n < 512 * 1024
        data = self.rfile.read(n)
        msg = json.loads(data)
        assert msg['kind'] in ['get', 'sync', 'set', 'remove']
        assert all('://' not in h and '/' not in h for h in msg.get('tabs', []))
        out = subprocess.run([HOST, ID], input=struct.pack('<I', n) + data, check=True, timeout=8,
                             capture_output=True, creationflags=subprocess.CREATE_NO_WINDOW).stdout
        assert struct.unpack('<I', out[:4])[0] == len(out) - 4
        self.send_response(200)
        self.send_header('Content-Type', 'application/json')
        self.end_headers()
        self.wfile.write(out[4:])


def browser_test(server):
    dest = HOME / 'extension'
    shutil.copytree(ROOT / 'src-tauri/extensions/chromium', dest)
    manifest = json.loads((dest / 'manifest.json').read_text(encoding='utf-8'))
    if not REAL_HOST:
        manifest['host_permissions'] = ['http://127.0.0.1/*']
    # Popup is opened in a background tab, without an actual toolbar click.
    manifest['permissions'].append('tabs')
    manifest.pop('optional_permissions')
    (dest / 'manifest.json').write_text(json.dumps(manifest), encoding='utf-8')
    bridge = """
    (() => {
      const send = (_,msg) => fetch('http://127.0.0.1:PORTPATH', {method:'POST',body:JSON.stringify(msg)}).then(r=>r.json());
      chrome.runtime.sendNativeMessage = send;
      chrome.runtime.connectNative = () => {
        let onMsg;
        return {
          onDisconnect:{addListener(){}},onMessage:{addListener(f){onMsg=f}},
          postMessage: msg => send('',msg).then(onMsg)
        };
      };
    })();
    """.replace("PORTPATH",str(server.server_port) + PATH)
    script = dest / 'background.js'
    if not REAL_HOST:
        script.write_text(bridge + script.read_text(encoding='utf-8'),encoding='utf-8')
    with sync_playwright() as pw:
        context = pw.chromium.launch_persistent_context(
            str(HOME / 'chromium'), headless=True,channel='chromium',
            args=[
                f'--disable-extensions-except={dest}', f'--load-extension={dest}',
                '--disable-background-networking','--disable-sync','--no-first-run',
                '--disable-features=HttpsUpgrades,HttpsFirstBalancedModeAutoEnable',
                '--proxy-server=http://127.0.0.1:' + PROXY,
                '--proxy-bypass-list=guard.test;*.guard.test',
                '--host-resolver-rules=MAP *.guard.test 127.0.0.1,MAP guard.test 127.0.0.1,MAP * ~NOTFOUND,EXCLUDE 127.0.0.1',
            ])
        try:
            context.set_default_timeout(6500)
            service = context.service_workers[0] if context.service_workers else context.wait_for_event('serviceworker')
            assert service.url == ID + 'background.js', service.url
            page = context.pages[0]

            def visit(name, want):
                url = f'http://{name}:{DIRECT}/check?t={time.time_ns()}'
                try:
                    target = context.new_page() if want == 'BLOCK' else page
                    res = target.goto(url, wait_until='commit')
                except Error as err:
                    if want == 'BLOCK' and 'ERR_BLOCKED_BY_CLIENT' in str(err):
                        target.close()
                        print(name + ' -> BLOCK')
                        return
                    raise
                assert res is not None and res.text() == want, (name, res.text() if res else 'no response',want)
                print(name + ' -> ' + want)

            def protection(on):
                for _ in range(100):
                    rows = service.evaluate("chrome.declarativeNetRequest.getDynamicRules()")
                    if bool(rows) == on:
                        return
                    time.sleep(.12)
                raise AssertionError(('browser rules', on, rows))

            visit('route.test','DIRECT')
            popup = context.new_page()
            page.bring_to_front()
            popup.goto(ID + 'popup.html')
            expect(popup.locator('h2')).to_have_text('route.test')
            popup.get_by_role('button', name='代理', exact=True).click()
            expect(popup.get_by_role('status')).to_contain_text('已加载')
            visit('route.test','PROXY')
            visit('sub.route.test','PROXY')
            visit('docs.route.test','DIRECT')
            visit('route.test','PROXY')
            popup.locator('select').first.select_option('chrome.exe')
            popup.get_by_text('包含子域名').click()
            popup.get_by_role('button',name='保存设置').click()
            expect(popup.get_by_role('status')).to_contain_text('已加载')
            visit('sub.route.test','DIRECT')
            visit('route.test','PROXY')
            visit('guard.test','DIRECT')
            print('OFFLINE')
            assert input() == 'ok'
            protection(True)
            visit('guard.test','BLOCK')
            visit('sub.guard.test','BLOCK')
            visit('docs.guard.test','DIRECT')
            visit('just.guard.test','DIRECT')
            visit('sub.just.guard.test','BLOCK')
            print('ONLINE')
            assert input() == 'ok'
            protection(False)
            visit('guard.test','DIRECT')
            mode = 'registered native messaging' if REAL_HOST else 'local stdio adapter'
            print(f'Chromium toolbar UI, {mode}, scope, DNR outage and recovery passed')
        finally:
            context.close()


if __name__ == '__main__':
    assert (HOME / 'data/service.json').is_file()
    http = ThreadingHTTPServer(('127.0.0.1', 0), Bridge)
    threading.Thread(target=http.serve_forever, daemon=True).start()
    if REAL_HOST:
        assert os.environ.get('RUNNER_ENVIRONMENT')=='github-hosted' and os.environ.get('GITHUB_ACTIONS')=='true'
        subprocess.run([HOST,'--ci-host','register'],check=True,timeout=10)
    try:
        browser_test(http)
        if REAL_HOST and os.environ.get("WINARTER_FIREFOX_TEST") == "1":
            from firefox_smoke import firefox_test
            firefox_test(ROOT, HOME, PROXY, DIRECT)
    finally:
        http.shutdown()
        http.server_close()
        if REAL_HOST:
            subprocess.run([HOST,'--ci-host','unregister'],check=True,timeout=10)
