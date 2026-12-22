"""Exercise the Firefox package with its real registered native messaging host.

Only called on a disposable GitHub Windows machine after the Chromium test.
"""
import json
import os
from pathlib import Path
import shutil
import time
from zipfile import ZipFile

from selenium import webdriver
from selenium.common.exceptions import WebDriverException
from selenium.webdriver.common.by import By
from selenium.webdriver.firefox.service import Service
from selenium.webdriver.support.ui import WebDriverWait


def make_addon(root, home):
    # The test page opens in an inactive tab. Pre-grant tabs in this copy
    # so it can see the active local site without an OS-level toolbar click.
    folder = root / "src-tauri/extensions/firefox"
    manifest = json.loads((folder / 'manifest.json').read_text(encoding='utf-8'))
    manifest['permissions'].append("tabs")
    manifest.pop('optional_permissions')
    manifest['background']['scripts'].append('open-test.js')
    popup = (folder / "popup.html").read_text(encoding='utf-8')
    path = home / 'winarter-qa.xpi'
    with ZipFile(path, 'w') as z:
        for asset in folder.iterdir():
            if asset.name not in ['manifest.json', 'popup.html']:
                z.write(asset, asset.name)
        z.writestr('manifest.json', json.dumps(manifest))
        z.writestr('popup.html', popup.replace('</body>', '<script src="click-test.js"></script></body>'))
        z.writestr('open-test.js', """
          browser.runtime.onInstalled.addListener(() =>
            browser.tabs.create({url: browser.runtime.getURL('popup.html'),active:false}));
        """)
        z.writestr('click-test.js', """
          // Operate the real popup while the website stays active.
          let clicked = false;
          setInterval(async () => {
            const select = document.querySelector('select');
            if (!clicked && select && document.querySelector('h2')?.innerText === 'firefox.route.test') {
              clicked = true;
              select.value = 'firefox.exe';
              select.dispatchEvent(new Event('change', {bubbles:true}));
              setTimeout(() => [...document.querySelectorAll('button')].find(b => b.innerText === '代理')?.click(),100);
            }
            if (document.querySelector('[role=status]')?.innerText.includes('已加载')) {
              const rules = await browser.declarativeNetRequest.getDynamicRules();
              document.title = rules.length ? 'Filtered' : 'Applied';
            }
          }, 150);
        """)
    return path


def firefox_test(root, home, proxy, direct):
    assert os.environ.get('GITHUB_ACTIONS') == 'true' and os.environ.get('RUNNER_ENVIRONMENT') == 'github-hosted'
    path = make_addon(root, home)
    binary = shutil.which('geckodriver') or Path(os.environ['GECKOWEBDRIVER']) / 'geckodriver.exe'
    options = webdriver.FirefoxOptions()
    options.add_argument('-headless')
    for key, value in {
        'network.proxy.type': 1,
        'network.proxy.http': '127.0.0.1',
        'network.proxy.http_port': int(proxy),
        'network.proxy.ssl': '127.0.0.1',
        'network.proxy.ssl_port': int(proxy),
        'network.proxy.no_proxies_on': 'guard.test,.guard.test,127.0.0.1',
        'network.dns.localDomains': 'guard.test,sub.guard.test,docs.guard.test',
        'network.trr.mode': 5,
        'dom.security.https_first': False,
        'dom.security.https_only_mode': False,
        'network.captive-portal-service.enabled': False,
        'network.connectivity-service.enabled': False,
    }.items():
        options.set_preference(key, value)
    service = Service(executable_path=str(binary), log_output=str(home / 'gecko.log'))
    with webdriver.Firefox(options=options, service=service) as driver:
        driver.set_page_load_timeout(10)
        wait = WebDriverWait(driver, 15, poll_frequency=.2)
        main = driver.current_window_handle

        def visit(name, want):
            url = f'http://{name}:{direct}/check?t={time.time_ns()}'
            try:
                driver.get(url)
            except WebDriverException as exc:
                if want == 'BLOCK' and any(s in exc.msg.lower() for s in ('blocked', 'denied', 'ns_error_content_blocked')):
                    print('Firefox', name, '-> BLOCK')
                    return
                raise
            actual = driver.find_element(By.TAG_NAME, 'body').text.strip()
            assert actual == want, (name, actual[:140], want)
            print('Firefox', name, '->', actual)

        visit('firefox.route.test', 'DIRECT')
        addon = driver.install_addon(str(path), temporary=True)
        assert addon == 'winarter@winarter.local'
        popup = wait.until(lambda d: next((w for w in d.window_handles if w != main), None))
        # Do not change the active tab while the popup is saving the rule.
        state = home / 'data/state.json'
        try:
            wait.until(lambda _: any(r['domain'] == 'firefox.route.test' and r['app'] == 'firefox.exe'
                                     for r in json.loads(state.read_text(encoding='utf8'))['policy']['rules']))
        except Exception:
            driver.switch_to.window(popup)
            print("Popup:", driver.find_element(By.TAG_NAME, 'body').text[:400], flush=True)
            raise

        def filtering(title):
            driver.switch_to.window(popup)
            wait.until(lambda d: d.title == title)
            driver.switch_to.window(main)

        filtering("Applied")
        visit('firefox.route.test', 'PROXY')
        print("FIREFOX_TABS")
        assert input() == 'ok'
        visit('guard.test', 'DIRECT')
        print("OFFLINE")
        assert input() == 'ok'
        filtering("Filtered")
        visit('guard.test', 'BLOCK')
        visit('sub.guard.test', 'BLOCK')
        visit('docs.guard.test', 'DIRECT')
        print("ONLINE")
        assert input() == 'ok'
        filtering("Applied")
        visit('guard.test', 'DIRECT')
        driver.uninstall_addon(addon)
        print('Firefox popup, native messaging, shared tabs, scoped proxy and site protection passed')
