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
            driver.get(url)
            actual = driver.find_element(By.TAG_NAME, 'body').text.strip()
            assert actual == want, (name, actual[:160], want)
            print('Firefox', name, '->', actual)

        def verify_sites(blocked):
            # Firefox leaves a blocked top-level navigation pending. Probe from
            # the allowed exception on the same loopback HTTP server instead.
            # Confirm all three are reachable both before and after protection.
            # A timeout, wrong response, CORS failure at baseline, or failure
            # of the exception is never a successful protection result.
            names = ['guard.test', 'sub.guard.test', 'docs.guard.test']
            expected = ['TypeError', 'TypeError', 'DIRECT'] if blocked else ['DIRECT'] * 3
            deadline = time.monotonic() + 14
            while True:
                urls = [f'http://{name}:{direct}/firefox-check?t={time.time_ns()}' for name in names]
                results = driver.execute_async_script("""
                    const [urls, finish] = arguments;
                    Promise.all(urls.map(async url => {
                      try {
                        const r = await fetch(url, {cache:'no-store',signal:AbortSignal.timeout(3000)});
                        return await r.text();
                      } catch (error) { return error.name; }
                    })).then(finish);
                """, urls)
                if results == expected:
                    print('Firefox same-IP main domain, subdomain, exception:', ', '.join(results))
                    return
                if results[-1] != 'DIRECT' or 'TimeoutError' in results or time.monotonic() > deadline:
                    raise AssertionError((names, results, expected))
                time.sleep(.35)

        visit('firefox.route.test', 'DIRECT')
        addon = driver.install_addon(str(path), temporary=True)
        assert addon == 'winarter@winarter.local'
        wait.until(lambda d: any(w != main for w in d.window_handles))
        # Stay on the ordinary web page. Verify the effect of the click in the
        # worker database and on the wire, without automating a privileged tab.
        state = home / 'data/state.json'
        wait.until(lambda _: any(r['domain'] == 'firefox.route.test' and r['app'] == 'firefox.exe'
                                 for r in json.loads(state.read_text(encoding='utf8'))['policy']['rules']))
        visit('firefox.route.test', 'PROXY')
        print("FIREFOX_TABS")
        assert input() == 'ok'
        visit('docs.guard.test', 'DIRECT')
        verify_sites(False)
        print("OFFLINE")
        assert input() == 'ok'
        verify_sites(True)
        print("ONLINE")
        assert input() == 'ok'
        verify_sites(False)
        visit('guard.test', 'DIRECT')
        driver.uninstall_addon(addon)
        print('Firefox popup, native messaging, shared tabs, scoped proxy and site protection passed')
