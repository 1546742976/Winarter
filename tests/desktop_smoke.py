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
    accelerators = []
    client_view = {}
    library = []
    manually_added = r'C:\Local\ManualRPG.exe'
    catalog_ops = []
    launches = []
    bindings = set()
    helpers = []
    watch = dict(watching=False, autostart=True)
    watch_actions = []
    def rpc(obj):
        if obj['op']=='pick':
            return manually_added
        if obj['op']=='gameLibrary':
            action=obj['action']
            catalog_ops.append(action)
            if action=='refresh':
                return True
            assert obj['app']==manually_added
            if action=='add':
                library.append(dict(app=manually_added,name='ManualRPG',source='手动添加',running=False))
            elif action=='remove':
                library[:]=[item for item in library if item['app']!=manually_added]
            else:
                raise AssertionError(action)
            return True
        if obj['op']=='gameClient':
            # Never open an actual accelerator while running UI tests.
            selected=(obj['game'],obj['client'])
            key=(*selected,obj.get('kind'))
            if obj['action']=='launch':
                launches.append(key)
                return dict(sent=key in bindings)
            if obj['action']=='bind': bindings.add(key)
            if obj['action']=='unbind': bindings.discard(key)
            return {kind:(*selected,kind) in bindings for kind in ('start','stop')}
        if obj['op']=='apps':
            dates = ['2024-02-29','2026-02-01']+[None]*4
            return [dict(name=n,path='C:\\Apps\\'+n+'.exe',running=i<3,online=i<2,installed=True,installDate=dates[i])
                    for i,n in enumerate(['Steam','Chrome','Telegram','微信','VS Code','Edge'])]+helpers
        if obj['op']=='options':
            return {"platform":"windows","autostart":False,"verge":False, "guardVersion":"0.1.0"}
        commands={'mcpStatus':'--mcp-status','mcpInstall':'--install-mcp',
                  'mcpCheck':'--check-mcp','mcpRemove':'--remove-mcp'}
        if obj['op'] in commands:
            return json.loads(subprocess.check_output(
                [EXE,commands[obj['op']]],env={**os.environ,'WINARTER_TEST_ROOT':str(home)},
                timeout=18,creationflags=getattr(subprocess,'CREATE_NO_WINDOW',0)))
        if obj['op']=='appProxy':
            action = obj['action']
            if action == 'watching':
                return watch['watching']
            if action in ('start','restart','enable','disable'):
                watch_actions.append(action)
                if action in ('start','restart'):
                    assert watch['watching'] == (action == 'restart')
                else:
                    watch['autostart'] = action == 'enable'
                watch['watching'] = action != 'disable'
            else:
                assert action in ('configure','check')
            s = rpc({'op':'state'})
            return dict(rev=s['rev'],port=7897,status='ready',**watch,healthy=watch['watching'],
                        system=True,envCount=5,linked=False,applied=False,
                        rows=[dict(id=r['id'],processes=1,local=2,external=0,known=True)
                              for r in s['policy']['rules'] if r['app'] and r['action']=='proxy'])
        req=urllib.request.Request(f"http://127.0.0.1:{ep['port']}/rpc",data=json.dumps(obj).encode(),headers={'Authorization':'Bearer '+ep['token'],'Content-Type':'application/json'})
        opener=urllib.request.build_opener(urllib.request.ProxyHandler({}))
        result=json.load(opener.open(req,timeout=5))
        if 'error' in result:
            print('Isolated RPC failure',obj['op'],result['error'])
            raise RuntimeError(result['error'])
        if obj['op'] in ('state','save','refresh'):
            result['data'].update(platform='windows',connections=flows,connectionCount=len(flows),accelerators=accelerators,gameLibrary=library)
            result['data'].update(client_view)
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
            # Isolated extension snapshots exercise the same Rust RPC that
            # receives authorized tab domains. No real tabs are read.
            before = rpc({'op':'state'})
            edge_exe = before['edge']['exe']
            def edge_sync(tabs):
                rpc(dict(op='extension',kind='sync',browser='edge:fixture',tabs=tabs,tabsAccess=True))
            edge_sync(['www.youtube.com','music.youtube.com','portal.example.edu.cn',
                       'www.douyin.com','unknown.example','https://github.com/login?discard=private'])
            tab('网站管理')
            button('Edge 自动分流').click()
            button('开启 Edge 自动分流').click()
            expect(button('关闭 Edge 自动分流')).to_be_visible()
            expect(page.locator('.edgeList .edgeItem')).to_have_count(5)
            button('Edge 筛选代理').click()
            expect(page.locator('.edgeList .edgeItem')).to_have_count(2)
            expect(page.locator('.edgeList')).to_contain_text('YouTube')
            button('Edge 筛选直连').click()
            expect(page.locator('.edgeList .edgeItem')).to_have_count(2)
            expect(page.locator('.edgeList')).to_contain_text('portal.example.edu.cn')
            if page.locator('.toast').is_visible(): page.locator('.toast').click()
            button('Edge 筛选全部').click()
            page.locator('.edgeList .edgeItem').filter(has_text='YouTube').click()
            page.get_by_label('Edge 当前域名').select_option(label='music.youtube.com')
            page.locator('main').evaluate('(el)=>el.scrollTop=0')
            shot('edge-auto')
            page.set_viewport_size({'width':900,'height':620})
            shot('edge-auto-small')
            page.set_viewport_size({'width':1220,'height':800})
            button('仅在 Edge 直连').click()
            expect(page.locator('aside.edgeDetail')).to_contain_text('网站规则')
            saved_edge=rpc({'op':'state'})
            assert saved_edge['policy']['edgeAuto']
            assert len(saved_edge['policy']['rules']) == len(before['policy']['rules'])+1
            picked=next(r for r in saved_edge['policy']['rules'] if r['domain']=='music.youtube.com')
            assert picked['app']==edge_exe and picked['action']=='direct'
            assert 'discard' not in json.dumps(saved_edge)
            button('关闭 Edge 自动分流').click()
            expect(button('开启 Edge 自动分流')).to_be_visible()
            assert not rpc({'op':'state'})['policy'].get('edgeAuto')
            button('取消这条例外').click()
            button('取消设置').click()
            expect(page.get_by_role('dialog')).to_have_count(0)
            expect(button('取消这条例外')).to_have_count(0)
            assert rpc({'op':'state'})['policy']==before['policy']
            edge_sync([])
            tab('网络概览')
            print('Edge automatic decisions, filtering, narrow layout and scoped exception passed')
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
            # An existing login entry must not hide a stopped watcher's start button.
            button('开启守护').click()
            expect(button('重启守护')).to_be_enabled()
            assert watch_actions == ['start'] and watch['autostart']
            page.locator('.appProxy').scroll_into_view_if_needed()
            shot('app-quick-watch')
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
            button('重启守护').click()
            expect(button('重启守护')).to_be_enabled()
            assert watch_actions == ['start', 'restart'] and watch['autostart']
            watch['watching'] = False
            page.evaluate("window.dispatchEvent(new Event('focus'))")
            expect(button('开启守护')).to_be_enabled()
            expect(button('取消登录自启')).to_be_visible()
            button('开启守护').click()
            expect(button('关闭守护')).to_be_enabled()
            assert watch['autostart']
            button('关闭守护').click()
            expect(button('开启登录自启')).to_be_enabled()
            button('开启守护').click()
            expect(button('重启守护')).to_be_enabled()
            assert not watch['autostart']
            button('开启登录自启').click()
            page.get_by_role('dialog').get_by_role('button',name='确认开启',exact=True).click()
            expect(button('重启守护')).to_be_enabled()
            assert watch_actions == ['start','restart','start','disable','start','enable'] and watch['autostart']
            page.locator('.proxyWatch').scroll_into_view_if_needed()
            shot('proxy-watch')
            print('One-click script start and restart preserve the login preference in both panels')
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
            # Use synthetic ports and paths only. Real ownership is covered by
            # IP Helper tests and the isolated Windows Mihomo check.
            client = r'C:\Games\Apex\r5apex_dx12.exe'
            booster = r'C:\Tools\GuGuai\GuGuai.exe'
            game=dict(app=client,name='Apex 英雄',links=[dict(network='tcp',gamePort=50211,acceleratorPort=39015)],
                      ports=[dict(network='tcp',port=3060,active=True),dict(network='udp',port=4260,active=False)])
            other=r'C:\Games\cs2.exe'
            uu=r'C:\Apps\UU\UU.exe'
            library.extend([dict(app=client,name=game['name'],source='Steam',running=True),
                            dict(app=other,name='Counter-Strike 2',source='Steam',running=False)])
            accelerators.append(dict(app=booster,launcher=booster,name='古怪加速器',running=True,games=[game],ambiguous=False))
            accelerators.append(dict(app=uu,launcher=uu,name='网易 UU',running=False,games=[],ambiguous=False))
            flows.extend([
                dict(id='game-a',app=booster,host='node.test',gameName=game['name'],gameApp=client,accelerator='古怪加速器',
                     network='tcp',sourcePort=55514,destinationPort=3060,chain=['DIRECT'],rule='fixture',download=5242880,upload=262144),
                dict(id='game-b',app=booster,host='updater.test',network='tcp',sourcePort=55516,destinationPort=443,
                     chain=['Relay A'],rule='fixture',download=1024,upload=256)])
            tab('游戏加速')
            card=page.locator('.gameCard')
            indicator=page.get_by_test_id('client-status')
            expected_rules=rpc({'op':'state'})['policy']['rules']
            # This fixture only supplies client presence. Never toggle real clients.
            for online,active,description in [
                    (False,True,'加速器独立运行'),(True,True,'均在运行'),
                    (True,False,'仅 Clash 在线'),(False,False,'未检测到正在运行'),
                    (False,True,'加速器独立运行')]:
                client_view['online']=online
                accelerators[0].update(running=active,games=[game] if active else [])
                expect(indicator).to_contain_text(description)
                assert rpc({'op':'state'})['policy']['rules']==expected_rules and not launches
            client_view.clear()
            print('Four independent client states preserve all saved routes and launch neither client')
            expect(card).to_contain_text('50211')
            expect(card).to_contain_text('39015')
            expect(card).to_contain_text('配置值')
            expect(card).to_contain_text('1 条连接')
            game_search=page.get_by_label('搜索游戏、加速器或端口',exact=True)
            game_search.fill('39015')
            game_search.press('Enter')
            expect(page.locator('.gameRow')).to_have_count(1)
            expect(page.locator('.gameRow')).to_contain_text('Apex 英雄')
            button('清空搜索').click()
            button('设置游戏规则').click()
            dialog=page.get_by_role('dialog')
            dialog.get_by_role('button',name='保存到本地').click()
            expect(card).to_contain_text('游戏规则 · 直连')
            button('端口跟随游戏规则').click()
            expect(dialog).to_contain_text('UDP 4260')
            button('开启跟随').click()
            expect(button('关闭端口跟随')).to_be_visible()
            shot('games')
            games_saved = rpc({'op':'state'})['policy']['rules']
            assert [x['gamePorts'] for x in games_saved if x['app']==client]==[True]
            assert not any(x['app']==booster for x in games_saved)
            assert '39015' not in json.dumps(games_saved)
            button('关闭端口跟随').click()
            expect(button('端口跟随游戏规则')).to_be_visible()
            button('查看流量').click()
            expect(page.locator('.monitor')).to_contain_text('Apex 英雄')
            expect(page.locator('.monitor')).to_contain_text('TCP 55514 → 3060')
            expect(page.locator('.monitor')).not_to_contain_text('updater.test')
            tab('网络监控')
            button('仅加速流量').click()
            expect(page.locator('.monitor > div:not(.header)')).to_have_count(1)
            button('仅加速流量').click()
            expect(page.locator('.monitor')).to_contain_text('updater.test')
            tab('游戏加速')
            expect(page.locator('.gameRow')).to_have_count(2)
            expect(page.locator('.installedClients')).to_contain_text('网易 UU')
            expect(page.get_by_label('Apex 英雄 加速器',exact=True)).to_have_value('')
            assert not launches
            button('Apex 英雄加速').click()
            button('确认加速').click()
            expect(button('Apex 英雄加速')).to_have_attribute('aria-pressed','true')
            assert not launches  # Already connected to this game.
            button('Apex 英雄直连').click()
            button('确认直连').click()
            expect(button('Apex 英雄直连')).to_have_attribute('aria-pressed','true')
            expect(page.locator('.libraryStatus').first).to_contain_text('仍在转接')
            expect(page.get_by_text('请在 古怪加速器 中停止加速「Apex 英雄」',exact=True)).to_be_visible()
            assert launches==[(client,booster,'stop')]
            page.get_by_label('Counter-Strike 2 加速器',exact=True).select_option(uu)
            button('Counter-Strike 2 设置').click()
            button('绑定加速快捷方式').click()
            expect(button('解除加速快捷方式')).to_be_visible()
            button('Counter-Strike 2加速').click()
            expect(button('Counter-Strike 2加速')).to_have_attribute('aria-pressed','true')
            expect(page.get_by_text('已向 网易 UU 发送加速请求，等待检测',exact=True)).to_be_visible()
            assert launches[-1]==(other,uu,'start')
            expect(page.locator('.libraryStatus').last).to_contain_text('等待加速器接管')
            saved={r['app']:r for r in rpc({'op':'state'})['policy']['rules'] if not r['domain']}
            assert saved[other]['gameMode']=='accelerate' and saved[other]['accelerator']==uu
            assert saved[other]['gamePorts'] and saved[other]['action']=='direct'
            assert saved[client]['gameMode']=='direct' and not saved[client].get('gamePorts')
            button('Counter-Strike 2 设置').click()
            shot('game-modes')
            # The two editions have exactly the same display name and binary name.
            regional = [r'C:\WeGameApps\CN\VALORANT-Win64-Shipping.exe',
                        r'C:\Riot Games\Global\VALORANT-Win64-Shipping.exe']
            for app,source in zip(regional,['WeGame','Riot']):
                library.append(dict(app=app,name='无畏契约',source=source,running=False))
            button('重新扫描游戏').click()
            expect(page.locator('.gameRow')).to_have_count(4)
            sources=page.get_by_label('游戏来源',exact=True)
            sources.select_option('WeGame')
            expect(page.locator('.gameRow')).to_have_count(1)
            expect(page.locator('.gameRow')).to_contain_text('WeGame')
            button('无畏契约直连').click()
            expect(button('无畏契约直连')).to_have_attribute('aria-pressed','true')
            sources.select_option('Riot')
            expect(button('无畏契约直连')).to_have_attribute('aria-pressed','false')
            button('无畏契约 编辑规则').click()
            expect(dialog.locator('input[list=appPaths]')).to_have_value(regional[1])
            dialog.get_by_label('分流策略').select_option('proxy')
            dialog.get_by_role('button',name='保存到本地').click()
            expect(dialog).to_have_count(0)
            sources.select_option('')
            before=rpc({'op':'state'})['policy']['rules']
            assert {r['app']:r['action'] for r in before if r['app'] in regional}==dict(zip(regional,['direct','proxy']))
            switch=button('古怪加速器 Clash 共存')
            switch.click()
            expect(dialog).to_contain_text(booster)
            dialog.get_by_role('button',name='关闭',exact=True).click()
            assert rpc({'op':'state'})['policy']['rules']==before
            switch.click()
            button('开启共存').click()
            expect(switch).to_have_attribute('aria-pressed','true')
            expect(switch).to_contain_text('共存已保存')
            expect(button('网易 UU Clash 共存')).to_have_attribute('aria-pressed','false')
            changes=[r for r in rpc({'op':'state'})['policy']['rules'] if r not in before]
            assert len(changes)==1 and changes[0]['app']==booster and changes[0]['action']=='direct'
            assert changes[0]['acceleratorBypass']
            shot('game-coexist')
            switch.click()
            button('关闭共存').click()
            expect(switch).to_have_attribute('aria-pressed','false')
            assert rpc({'op':'state'})['policy']['rules']==before
            button('添加游戏').click()
            expect(button('ManualRPG 设置')).to_be_visible()
            button('添加游戏').click()
            expect(page.locator('.gameRow')).to_have_count(1)
            button('清空搜索').click()
            button('ManualRPG 设置').click()
            button('移出游戏库').click()
            button('确认移除').click()
            expect(button('ManualRPG 设置')).to_have_count(0)
            assert catalog_ops==['refresh','add','remove']
            assert rpc({'op':'state'})['policy']['rules']==before and len(launches)==2
            print('Non-Steam editions, source filter, independent routing, coexistence toggle and manual library passed')
            button('应用详情').click()
            expect(page.locator('.gameHint')).to_contain_text('古怪加速器')
            print('Game library, auto selection, client switching, shortcuts, flow filter and port ownership passed')
            tab('设置')
            bypass=button('独立直连 · 绕过 Clash')
            expect(bypass).to_be_disabled()
            client_view.update(online=True,applied=True,linked=True,tun=True)
            expect(page.get_by_text('请关闭 Clash TUN 模式。',exact=False)).to_be_visible()
            expect(bypass).to_be_disabled()
            client_view['tun']=False
            expect(bypass).to_be_enabled()
            bypass.click()
            expect(dialog).to_contain_text('已有连接无法迁移')
            dialog.get_by_role('button',name='关闭',exact=True).click()
            # Only the view is simulated here. tests/bypass.mjs holds actual
            # sockets over a core restart and checks the original client.
            client_view['bypassCount']=1
            flows.append(dict(id='independent',app=client,host='bypass.test',bypass=True,network='tcp',sourcePort=55520,
                              destinationPort=443,chain=['DIRECT'],rule='Winarter',download=400,upload=120))
            tab('网络监控')
            paths=page.get_by_label('直连路径',exact=True)
            paths.select_option('bypass')
            expect(page.locator('.monitor')).to_contain_text('bypass.test')
            expect(page.locator('.monitor')).not_to_contain_text('node.test')
            paths.select_option('core')
            expect(page.locator('.monitor')).not_to_contain_text('bypass.test')
            expect(page.locator('.monitor')).to_contain_text('经 Clash 直连')
            paths.select_option('all')
            client_view.clear()
            flows.pop()
            tab('设置')
            print('Independent routing availability, TUN gate and two live path filters passed')
            keep=button('Clash 退出时保持直连')
            prior_rules=rpc({'op':'state'})['policy']['rules']
            expect(keep).to_have_attribute('aria-pressed','false')
            keep.click()
            expect(dialog).to_contain_text('未受保护的程序')
            button('开启恢复').click()
            expect(keep).to_have_attribute('aria-pressed','true')
            assert rpc({'op':'state'})['policy']['keepDirect']
            keep.click()
            button('关闭恢复').click()
            expect(keep).to_have_attribute('aria-pressed','false')
            assert rpc({'op':'state'})['policy']['rules']==prior_rules
            assert not (home/'data/direct-lease.json').exists()
            connector = home/'data'/'MCP'/('winarter-mcp.exe' if os.name=='nt' else 'winarter-mcp')
            expect(button('安装 MCP 服务')).to_be_enabled()
            assert not connector.parent.exists()
            expect(page.locator('.mcpSetup')).to_have_count(0)
            button('安装 MCP 服务').click()
            success = '4 个工具 · 已连接后台'
            expect(page.locator('.mcpStatus')).to_contain_text(success,timeout=18000)
            assert connector.is_file()
            page.locator('.mcpSetup summary').click()
            expect(page.locator('.mcpSetup pre')).to_contain_text('winarter-mcp')
            page.get_by_label('MCP 配置格式').select_option('json')
            settings = json.loads(page.locator('.mcpSetup pre').inner_text())['mcpServers']['winarter']
            assert settings == dict(command=str(connector),args=['--mcp'])
            button('检测 MCP 连接').click()
            expect(page.locator('.mcpStatus')).to_contain_text(success,timeout=18000)
            tab('网络概览')
            tab('设置')
            button('卸载 MCP 服务').click()
            button('确认卸载').click()
            expect(button('安装 MCP 服务')).to_be_enabled(timeout=10000)
            assert not connector.exists() and not (connector.parent/'installed.json').exists()
            print('Optional MCP install, independent connector, status, config and uninstall passed')
            button('暂停记录').click()
            expect(button('继续记录')).to_be_attached()
            button('继续记录').click()
            expect(button('暂停记录')).to_be_attached()
            # Chrome already has a process-wide proxy. Add a direct exception
            # via the real editor, then check both automatic orderings.
            tab('规则管理')
            ordering=page.get_by_label('排序方式')
            ordering.select_option('app')
            expect(ordering).to_have_value('app')
            expect(page.get_by_text('限定应用的网站规则优先',exact=False)).to_be_visible()
            button('添加规则').click()
            dialog=page.get_by_role('dialog')
            dialog.get_by_placeholder('github.com').fill('scoped.test')
            dialog.get_by_placeholder('所有应用').fill('Chrome.exe')
            dialog.locator('select').first.select_option('direct')
            dialog.get_by_role('button',name='保存到本地').click()
            expect(dialog).to_have_count(0)
            expect(page.locator('.ruleItem').first).to_contain_text('scoped.test')
            page.get_by_placeholder('chrome.exe 或程序完整路径').fill(r'C:\Apps\Chrome.exe')
            for mode in ['app','site','app']:
                if ordering.input_value()!=mode:
                    ordering.select_option(mode)
                    expect(ordering).to_have_value(mode)
                for host,action in [('sub.scoped.test','直连'),('unrelated.test','默认代理')]:
                    page.get_by_placeholder('github.com').fill(host)
                    button('预测匹配结果').click()
                    expect(page.locator('aside.detail h3')).to_have_text(action)
                assert rpc({'op':'state'})['conflicts']==[]
            print('App-specific website rule overrides the app in both automatic modes')
            for w,h in [(900,620),(1440,900)]:
                page.set_viewport_size({'width':w,'height':h})
                for i,name in enumerate(['网络概览','应用管理','网站管理','规则管理','网络监控','安全保护','设置','游戏加速']):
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
