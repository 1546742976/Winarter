"""Exercise the embedded Tauri frontend, real WebView2, IPC and isolated worker.
Build a debug, custom-protocol executable with tests/webview.json first.
"""
import json
import os
from pathlib import Path
import secrets
import socket
import subprocess
import tempfile
import time
import urllib.request

from playwright.sync_api import sync_playwright, expect

ROOT = Path(__file__).resolve().parents[1]
EXE = ROOT / 'src-tauri/target/debug/winarter.exe'
OPENER = urllib.request.build_opener(urllib.request.ProxyHandler({}))


def verify_service_detection(page, home, binary):
    """Launch a disposable service-mode core after the UI is already open."""
    page.locator("nav").get_by_role("button", name="设置").click()
    expect(page.get_by_role("button", name="安装 MCP 服务", exact=True)).to_be_enabled()
    assert not (home / "data/MCP").exists()
    page.get_by_role("button", name="安装 MCP 服务", exact=True).click()
    expect(page.locator(".mcpStatus")).to_contain_text("4 个工具 · 已连接后台", timeout=16000)
    assert (home / "data/MCP/winarter-mcp.exe").is_file()
    page.get_by_role("button", name="检测 MCP 连接").click()
    expect(page.locator(".mcpStatus")).to_contain_text("4 个工具 · 已连接后台", timeout=10000)
    page.get_by_role("button", name="卸载 MCP 服务", exact=True).click()
    page.get_by_role("button", name="确认卸载", exact=True).click()
    expect(page.get_by_role("button", name="安装 MCP 服务", exact=True)).to_be_enabled()
    assert not (home / "data/MCP/winarter-mcp.exe").exists()
    attach = page.get_by_role("button", name="备份并接入", exact=True)
    expect(attach).to_be_disabled()
    owner = secrets.token_hex(32)
    folder = home / "verge"
    folder.mkdir(exist_ok=True)
    config = folder / "clash-verge.yaml"
    config.write_text(json.dumps({
        "mode": "rule", "external-controller": "",
        "external-controller-pipe": r"\\.\pipe\verge-mihomo-sidecar-release-" + owner,
        "proxies": [{"name": "Local test", "type": "http", "server": "127.0.0.1", "port": 9}],
        "rules": ["MATCH,DIRECT"],
    }), encoding="utf-8")
    (folder / "profiles.yaml").write_text("items: []\n", encoding="utf-8")
    core = subprocess.Popen(
        [binary, "-d", folder, "-f", config, "-ext-ctl-pipe",
         r"\\.\pipe\verge-mihomo-production-" + owner],
        creationflags=subprocess.CREATE_NO_WINDOW, stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    try:
        # Let the worker find the new core without a button click.
        expect(page.get_by_text("已连接 Clash Verge Rev", exact=True)).to_be_visible(timeout=13000)
        expect(page.get_by_text("服务模式 · 规则模式 · 1 个策略组或节点", exact=False)).to_be_visible()
        expect(attach).to_be_enabled()
        assert core.poll() is None
    finally:
        if core.poll() is None:
            core.terminate()
        core.wait(5)
    page.get_by_role("button", name="重新检测").click()
    expect(page.get_by_text("已找到配置，等待内核连接", exact=True)).to_be_visible()
    expect(attach).to_be_disabled()
    print("WebView2: automatically detected service pipe without HTTP, refresh detected shutdown")


def smoke(tmp):
    home = Path(tmp)
    with socket.socket() as sock:
        sock.bind(('127.0.0.1', 0))
        endpoint = '127.0.0.1:' + str(sock.getsockname()[1])
    env = dict(os.environ, WINARTER_TEST_ROOT=tmp,
               WEBVIEW2_USER_DATA_FOLDER=str(home / 'WebView'),
               WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS='--remote-debugging-address=127.0.0.1 --remote-debugging-port='
               + endpoint.split(':')[1] + ' --disable-background-networking --no-first-run')
    embedded = os.environ.get("WINARTER_EMBEDDED_TEST") == '1'
    if embedded:
        env.pop('WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS')
        (home / 'data').mkdir(exist_ok=True)
        (home / 'data/ExampleGame.exe').write_bytes(b'non-executable game catalog fixture')
    proc = subprocess.Popen([EXE], env=env, creationflags=subprocess.CREATE_NO_WINDOW)
    try:
        if embedded:
            db = home / 'data/state.json'
            try:
                proc.wait(75)
            except subprocess.TimeoutExpired:
                version = json.loads(db.read_text(encoding='utf8'))['rev'] if db.exists() else 0
                raise RuntimeError(f'WebView2 did not finish at revision {version}') from None
            assert proc.returncode == 0 and db.exists(), 'No embedded UI result'
            raw = db.read_text(encoding='utf8')
            policy = json.loads(raw)['policy']
            assert 'private-path' not in raw
            assert policy['manual'] and policy['historyPaused'], 'WebView did not finish all steps'
            assert not (home / "data/MCP/winarter-mcp.exe").exists()
            assert json.loads((home / "data/extra-games.json").read_text(encoding="utf8")) == []
            assert (home / 'data/ExampleGame.exe').read_bytes() == b'non-executable game catalog fixture'
            assert [(r['domain'],r['action']) for r in policy['rules']] == [('docs.example.org','direct'),('example.org','proxy')]
            print('Embedded WebView2: IPC, website rules, drop, conflict repair and privacy passed')
            return
        with sync_playwright() as p:
            seen = []
            for _ in range(110):
                assert proc.poll() is None, 'Tauri startup failed'
                try:
                    with OPENER.open('http://' + endpoint + '/json/list', timeout=.3) as res:
                        seen = [target.get('url','') for target in json.load(res)]
                        if any(url.startswith(('http://tauri.localhost', 'https://tauri.localhost')) for url in seen):
                            break
                except OSError:
                    pass
                time.sleep(.1)
            else:
                raise RuntimeError(f"Embedded page did not start. Worker started: {(home / 'data/service.json').exists()}, "
                                   f"WebView2 data: {(home / 'WebView').exists()}, test targets: {seen[:2]}")
            browser = p.chromium.connect_over_cdp('http://' + endpoint, timeout=8000)
            page = next(p for p in browser.contexts[0].pages if 'tauri.localhost' in p.url)
            page.set_default_timeout(7000)
            expect(page.get_by_text("本地编辑模式", exact=False)).to_be_attached()
            assert page.evaluate('document.title') == 'Winarter'
            details = page.evaluate("window.__TAURI_INTERNALS__.invoke('rpc',{req:{op:'options'}})")
            assert details['platform'] == 'windows' and not details['verge']
            page.locator('nav').get_by_role('button', name='应用管理').click()
            app_rows = page.locator('.list .item')
            page.get_by_role('button', name='筛选未设置', exact=True).click()
            expect(app_rows.first).to_be_visible()
            for action in ['筛选直连','筛选代理']:
                page.get_by_role('button', name=action, exact=True).click()
                expect(app_rows).to_have_count(0)
            page.get_by_label('筛选依据').select_option('live')
            page.get_by_role('button', name='筛选暂无去向', exact=True).click()
            expect(app_rows.first).to_be_visible()
            print('WebView2: app routing filters and offline visibility passed')
            page.locator('nav').get_by_role('button', name='网站管理').click()
            page.get_by_role('button', name='添加网站').first.click()
            page.get_by_placeholder('github.com').fill('https://example.org/private-path?x=1')
            page.get_by_role('button', name='保存到本地').click()
            expect(page.get_by_role('dialog')).to_have_count(0)
            raw = (home / 'data/state.json').read_text(encoding='utf-8')
            assert 'private-path' not in raw
            assert json.loads(raw)['policy']['rules'][0]['domain'] == 'example.org'
            print('WebView2 → Tauri IPC → Rust worker → domain persisted')
            page.get_by_role('button', name='添加网站').first.click()
            dialog = page.get_by_role('dialog')
            dialog.get_by_placeholder('github.com').fill('docs.example.org')
            dialog.locator('select').first.select_option('direct')
            dialog.get_by_role('button', name='保存到本地').click()
            expect(dialog).to_have_count(0)
            page.locator('nav').get_by_role('button', name='规则管理').click()
            rows = page.locator('.ruleItem')
            expect(rows).to_have_count(2)
            expect(rows.first).to_contain_text('docs.example.org')
            rows.first.locator('span').first.drag_to(rows.nth(1))
            expect(dialog).to_contain_text('发现 1 处规则冲突')
            dialog.get_by_role('button', name='忽略并保存').click()
            expect(page.get_by_text('被第 1 条覆盖')).to_be_visible()
            page.get_by_role('button', name='一键修复 1 处冲突').click()
            expect(rows.first).to_contain_text('docs.example.org')
            expect(page.get_by_text('被第 1 条覆盖')).to_have_count(0)
            expect(page.get_by_label('排序方式')).to_have_value('manual')
            saved = json.loads((home / 'data/state.json').read_text(encoding='utf-8'))
            assert [r['action'] for r in saved['policy']['rules']] == ['direct','proxy']
            print('WebView2 rule drag → ignore conflict → repair persisted')
            if os.environ.get("MIHOMO"):
                verify_service_detection(page, home, os.environ["MIHOMO"])
            page.evaluate("void window.__TAURI_INTERNALS__.invoke('window_action',{action:'shutdown'})")
            proc.wait(8)
            assert proc.returncode == 0
    finally:
        if proc.poll() is None:
            proc.terminate()
            proc.wait(5)
        service = home / 'data/service.json'
        if service.exists() and json.loads(service.read_text(encoding='utf-8')).get('port'):
            ep = json.loads(service.read_text(encoding='utf-8'))
            req = urllib.request.Request('http://127.0.0.1:' + str(ep['port']) + '/rpc', data=b'{"op":"shutdown"}',
                                         headers={'Authorization': 'Bearer ' + ep['token']})
            try:
                OPENER.open(req, timeout=3).close()
            except OSError:
                pass
        time.sleep(.5)


if __name__ == '__main__':
    assert os.name == 'nt' and EXE.is_file()
    with tempfile.TemporaryDirectory(prefix='winarter-qa-', ignore_cleanup_errors=True) as temp:
        smoke(temp)
