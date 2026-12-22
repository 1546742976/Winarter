"""Headless regression for the built React UI with a real, isolated Rust worker.
Run after npm run build and cargo build --bins. Requires Python Playwright.
"""
import http.server
import functools
import json
import os
from pathlib import Path
import subprocess
import tempfile
import threading
import time
import urllib.request
from playwright.sync_api import sync_playwright, expect

ROOT = Path(__file__).resolve().parents[1]
EXE = ROOT / "src-tauri/target/debug" / ("winarter.exe" if os.name == 'nt' else 'winarter')
OUT = ROOT / ".screens"
OUT.mkdir(exist_ok=True)
class Quiet(http.server.SimpleHTTPRequestHandler):
    def log_message(self, *args): pass

def test(home):
    state = home / 'data/service.json'
    for _ in range(100):
        if state.exists(): break
        time.sleep(.1)
    ep = json.loads(state.read_text(encoding='utf8'))
    flows = []
    helpers = []
    def rpc(obj):
        if obj['op']=='apps':
            dates = ['2024-02-29','2026-02-01']+[None]*4
            return [dict(name=n,path='C:\\Apps\\'+n+'.exe',running=i<3,online=i<2,installed=True,installDate=dates[i])
                    for i,n in enumerate(['Steam','Chrome','Telegram','微信','VS Code','Edge'])]+helpers
        if obj['op']=='options':
            return {"platform":"windows","autostart":False,"verge":False, "guardVersion":"0.1.0"}
        if obj['op']=='appProxy':
            assert obj['action'] in ('configure','check')
            s = rpc({'op':'state'})
            return dict(rev=s['rev'],port=7897,status='ready',watching=True,healthy=True,
                        system=True,envCount=5,autostart=True,linked=False,applied=False,
                        rows=[dict(id=r['id'],processes=1,local=2,external=0,known=True)
                              for r in s['policy']['rules'] if r['app'] and r['action']=='proxy'])
        req=urllib.request.Request(f"http://127.0.0.1:{ep['port']}/rpc",data=json.dumps(obj).encode(),headers={'Authorization':'Bearer '+ep['token'],'Content-Type':'application/json'})
        opener=urllib.request.build_opener(urllib.request.ProxyHandler({}))
        result=json.load(opener.open(req,timeout=5))
        if 'error' in result: raise RuntimeError(result['error'])
        if flows and obj['op'] in ('state','save','refresh'):
            result['data'].update(platform='windows',connections=flows,connectionCount=len(flows))
        return result['data']
    server=http.server.ThreadingHTTPServer(('127.0.0.1',0),functools.partial(Quiet,directory=str(ROOT/'dist')))
    threading.Thread(target=server.serve_forever,daemon=True).start()
    errors=[]
    try:
        with sync_playwright() as p:
            options={'headless':True}
            if os.name=='nt': options['channel']='chromium' if os.getenv('WINARTER_REAL_HOST')=='1' else 'msedge'
            browser=p.chromium.launch(**options)
            page=browser.new_page(viewport={'width':1220,'height':800})
            page.set_default_timeout(5000)
            page.on('pageerror',lambda e: errors.append(str(e)))
            page.expose_function('testRpc',rpc)
            page.add_init_script("window.__TAURI_INTERNALS__={invoke:(command,args)=>command==='rpc'?window.testRpc(args.req):Promise.resolve()}")
            page.goto(f'http://127.0.0.1:{server.server_port}')
            def button(name): return page.get_by_role('button',name=name,exact=True).first
            def shot(name):
                page.mouse.move(5,5)
                page.screenshot(path=str(OUT/(name+'.png')))
                assert page.locator('main').evaluate('(el)=>el.scrollWidth<=el.clientWidth+1'),name
            def tab(name):
                page.locator('nav').get_by_role('button',name=name,exact=True).click()
            expect(page.get_by_text('本地编辑模式',exact=False)).to_be_visible()
            shot('dashboard')
            tab('应用管理')
            button('Steam直连').click()
            expect(button('Steam直连')).to_have_attribute('aria-pressed','true')
            shot('apps')
            # Controlled connections make real-vs-configured routing deterministic.
            for i,(exe,chain) in enumerate([('Steam',['DIRECT']),('Chrome',['Relay A','Group']),('Chrome',['DIRECT']),('Telegram',['Relay B'])]):
                flows.append(dict(id=str(i),app='C:\\Apps\\'+exe+'.exe',host=f'example{i}.test',
                                  chain=chain,rule='fixture',download=i*4096,upload=123))
            button('Chrome代理').click()
            expect(button('Chrome代理')).to_have_attribute('aria-pressed','true')
            items=page.locator('.list .item')
            button('筛选直连').click()
            expect(items).to_have_count(1)
            expect(items.first).to_contain_text('Steam')
            button('筛选未设置').click()
            expect(items).to_have_count(4)
            expect(items.first).to_contain_text('Telegram')
            button('筛选代理').click()
            expect(items).to_have_count(1)
            expect(items.first).to_contain_text('直连 / 代理')
            button('检测与配置').click()
            expect(page.locator('.appProxy')).to_contain_text('本机代理 2')
            expect(button('代理启动')).to_be_disabled()
            page.get_by_label('筛选依据').select_option('live')
            button('筛选代理').click()
            expect(items).to_have_count(2)
            page.locator('main').evaluate('(el)=>el.scrollTo(0,0)')
            page.locator('.trafficFilters').get_by_role('button',name='筛选代理').evaluate('(el)=>el.getAnimations().forEach(a=>a.finish())')
            shot('proxy-lookup')
            button('筛选直连').click()
            expect(items).to_have_count(2)
            button('筛选暂无去向').click()
            expect(items).to_have_count(3)
            button('筛选代理').click()
            button('查看 2 条 ›').click()
            expect(page.locator('.monitor > div:not(.header)')).to_have_count(2)
            button('筛选代理').click()
            expect(page.locator('.monitor')).to_contain_text('Relay A')
            expect(page.locator('.monitor')).not_to_contain_text('example2.test')
            tab('安全保护')
            expect(button('更新服务')).to_be_visible()
            expect(button('关闭守护')).to_be_visible()
            print('Traffic filters and per-application diagnostics passed using local fixtures')
            tab('网站管理')
            for host in ['https://GitHub.com/repo?id=private','docs.github.com']:
                button('添加网站').click()
                dialog=page.get_by_role('dialog')
                dialog.get_by_placeholder('github.com').fill(host)
                if host.startswith('docs'):dialog.locator('select').first.select_option('direct')
                dialog.get_by_role('button',name='保存到本地').click()
                expect(dialog).to_have_count(0)
            shot('sites')
            expect(page.locator('.list .groupLine')).to_have_count(1)
            button('展开 GitHub').click()
            expect(page.locator('.list .nested')).to_have_count(2)
            button('筛选直连').click()
            expect(items).to_have_count(1)
            expect(items.first).to_contain_text('docs.github.com')
            button('筛选代理').click()
            expect(items).to_have_count(1)
            expect(items.first.locator('.name')).to_have_attribute('title','github.com')
            button('筛选未设置').click()
            expect(items).to_have_count(0)
            button('筛选全部').click()
            button('合并子域名').click()
            expect(items).to_have_count(2)
            button('合并子域名').click()
            expect(items).to_have_count(1)
            flows.extend([
                dict(id='web1', host='docs.github.com', app='Web.exe', chain=['Relay B'], download=30, upload=1, rule='fixture'),
                dict(id='web2', host='github.com', app='Web.exe', chain=['DIRECT'], download=12, upload=1, rule='fixture')
            ])
            button('联网中').click()
            page.get_by_label('筛选依据').select_option('live')
            button('筛选直连').click()
            expect(page.locator(".list .name[title='github.com']")).to_have_count(1)
            button('筛选代理').click()
            expect(page.locator(".list .name[title='docs.github.com']")).to_have_count(1)
            tab('网络监控')
            page.get_by_label('筛选依据').select_option('website')
            button('筛选直连').click()
            expect(page.locator('.monitor')).to_contain_text('docs.github.com')
            expect(page.locator('.monitor')).to_contain_text('Relay B')
            button('筛选代理').click()
            expect(page.locator('.monitor')).not_to_contain_text('docs.github.com')
            expect(page.locator('.monitor')).to_contain_text('github.com')
            tab('规则管理')
            page.get_by_placeholder('github.com').fill('docs.github.com')
            button('预测匹配结果').click()
            expect(page.get_by_text('命中 · #1',exact=False)).to_be_visible()
            page.get_by_role('button',name='下移').first.click()
            expect(page.get_by_text('发现 1 处规则冲突')).to_be_visible()
            button('一键修复').click()
            expect(page.get_by_role('dialog')).to_have_count(0)
            assert rpc({'op':'state'})['policy']['rules'][0]['domain']=='docs.github.com'
            rows = page.locator('.ruleItem')
            rows.first.locator('span').first.drag_to(rows.nth(1))
            expect(page.get_by_text('发现 1 处规则冲突')).to_be_visible()
            button('忽略并保存').click()
            expect(page.get_by_text('被第 1 条覆盖')).to_be_visible()
            button('一键修复 1 处冲突').click()
            expect(page.get_by_text('被第 1 条覆盖')).to_have_count(0)
            assert rpc({'op':'state'})['policy']['rules'][0]['domain']=='docs.github.com'
            shot('rules')
            rpc({'op':'extension','kind':'sync','browser':'chrome:test',
                 'tabs':['github.com','inherited.github.com','docs.github.com','help.example.org','example.net']})
            tab('网站管理')
            button('打开的标签页').click()
            button('筛选未设置').click()
            expect(items).to_have_count(2)
            button('筛选代理').click()
            expect(page.locator('.list .groupLine')).to_have_count(1)
            button('筛选全部').click()
            page.get_by_label('全选未设置项').check()
            button('批量直连').click()
            expect(page.get_by_text('已保存到本地',exact=False)).to_be_visible()
            tab('规则管理')
            expect(page.locator('main').get_by_text('example.net',exact=False).first).to_be_attached()
            saved=rpc({'op':'state'})['policy']['rules']
            assert [r['action'] for r in saved if r['domain']=='github.com']==['proxy']
            assert len([r for r in saved if 'example.' in r['domain'] and r['action']=='direct'])==2
            assert not any(r['domain']=='inherited.github.com' for r in saved)
            tab('应用管理')
            button('已安装').click()
            page.get_by_label('应用排序').select_option('newest')
            expect(items.first).to_contain_text('Chrome')
            page.get_by_label('应用排序').select_option('oldest')
            expect(items.first).to_contain_text('Steam')
            page.get_by_label('应用排序').select_option('smart')
            helpers.extend([dict(name=n,path='C:\\Tools\\Widget\\'+n+'.exe',running=True,online=False,installed=(n=='Widget'))
                            for n in ['Widget','WidgetHelper','WidgetService']])
            button('全部应用').click()
            button('重新扫描').click()
            button('展开 Widget').click()
            expect(page.locator('.list .nested')).to_have_count(3)
            button('补全代理').click()
            expect(page.get_by_role('dialog')).to_contain_text('3 个程序')
            button('确认代理').click()
            expect(page.get_by_role('dialog')).to_have_count(0)
            expect(page.locator('.groupLine')).to_contain_text('代理 3')
            after = rpc({'op':'state'})['policy']['rules']
            assert len([r for r in after if 'Widget' in r['app'] and r['action']=='proxy'])==3
            assert all(any(x==r for x in after) for r in saved)
            print('Grouped apps, installation order, inherited site filters and scoped batch actions passed')
            tab('设置')
            button('暂停记录').click()
            expect(button('继续记录')).to_be_attached()
            button('继续记录').click()
            expect(button('暂停记录')).to_be_attached()
            for w,h in [(900,620),(1440,900)]:
                page.set_viewport_size({'width':w,'height':h})
                for i,name in enumerate(['网络概览','应用管理','网站管理','规则管理','网络监控','安全保护','设置']):
                    tab(name)
                    shot(f'page-{i}-{w}')
            assert not errors,errors
            assert 'private' not in (home/'data/state.json').read_text(encoding='utf8')
            browser.close()
            print("Desktop UI / Rust worker smoke test passed")
    finally:
        server.shutdown()
        server.server_close()
        rpc({'op':'shutdown'})

if __name__=='__main__':
    with tempfile.TemporaryDirectory(prefix='winarter-ui-') as tmp:
        proc=subprocess.Popen([EXE,'--worker'],env={**os.environ,'WINARTER_TEST_ROOT':tmp},creationflags=getattr(subprocess,'CREATE_NO_WINDOW',0))
        try: test(Path(tmp))
        finally:
            try:proc.wait(4)
            except subprocess.TimeoutExpired:proc.terminate();proc.wait(5)
