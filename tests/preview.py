"""Render documentation screenshots from the built frontend with synthetic local data."""
from desktop_smoke import http, threading, functools, Quiet, ROOT, sync_playwright, expect
import os
import sys

SAMPLE = r"""
let tick=0;
const apps=[
    ["Chrome","chrome","direct"],["Visual Studio Code","Code","proxy"],
    ["Steam","steam","direct"],["Firefox","firefox","proxy"],
    ["Telegram","Telegram","proxy"],["Microsoft Edge","msedge","follow"],
    ["Git","git","proxy"],["微信","Weixin","direct"],["网易云音乐","cloudmusic","direct"]
].map(([name,exe,action],i)=>({name,path:'C:\\Apps\\'+exe+'.exe',action,running:i<6,online:i<4,installed:true}));
const sites=[
    ["docs.github.com","direct"],["github.com","proxy"],["githubusercontent.com","proxy"],
    ["microsoft.com","follow"],["npmjs.org","proxy"],["mozilla.org","proxy"],
    ["openstreetmap.org","direct"],["rust-lang.org","proxy"],["tauri.app","proxy"]
];
const row=(id,app,domain,action)=>({id,app,domain,action,disabled:false,exact:false,target:'',backup:''});
const rules=[...sites.map(([host,action],i)=>row('s'+i,'',host,action)),...apps.map((a,i)=>row('a'+i,a.path,'',a.action))];
const policy={rules,manual:false,appsFirst:false,defaultProxy:'自动选择',lastResort:'block',protect:true,history:false,historyPaused:false};
const hosts=["docs.github.com","github.com","microsoft.com","mozilla.org"];
const connections=Array.from({length:36},(_,i)=>({id:String(i),app:apps[i%4].path,host:hosts[i%4],chain:i%2===0?["DIRECT"]:["自动选择"],download:1582337,upload:45722,rule:"SubRules"}));
const rates=[7,8,6,6.5,5.1,5.7,8.4,9.1,8.2,8.9,9,10,11,9.2,7,8.1,11.3,13.4,12.3,11.1,12,10.1,8.5,10.7,11,8.9,8.2,6.9,7.2,5.8,6.6,7,9,13.3,14.5,13,14.4,11,9.3,10,8.8,7.9,5.2,6.5,6.1,9.6,7.4,7.2,7.9,9.4,8.2,11.4,14.1,15.2,12.5,11,11.1,10.6,10.7,12.8];
const extra={platform:"windows"};
if(location.search==="?games"){
    const installed=(app,name,running=false,source="Steam")=>({app:"C:\\Games\\"+app, name,running,source});
    const apex=installed("r5apex_dx12.exe","Apex 英雄",true), cs=installed("cs2.exe","Counter-Strike 2");
    const league=installed("League of Legends.exe","英雄联盟",false,"WeGame");
    const riot=installed("VALORANT-Win64-Shipping.exe","无畏契约",false,"Riot");
    const relay="C:\\Games\\GuGuai\\GuGuai.exe", uu="C:\\Games\\UU\\UU.exe";
    extra.gameLibrary=[apex,cs,league,riot];
    extra.accelerators=[
        {name:"古怪加速器",app:relay,launcher:relay,running:true,ambiguous:false,games:[
            {...apex,links:[{network:"tcp",gamePort:50211,acceleratorPort:39015}],
            ports:[{network:"tcp",port:3060,active:true},{network:"udp",port:4260,active:false}]}
        ]},
        {name:"网易 UU",app:uu,launcher:uu,running:false,ambiguous:false,games:[]}
    ];
    extra.gameRoutes=[];
    rules.push({...row("apex",apex.app,"","direct"),gameMode:"accelerate",gamePorts:true},
               {...row("cs",cs.app,"","direct"),gameMode:"direct",accelerator:uu},
               {...row("relay",relay,"","direct"),acceleratorBypass:true},row("riot",riot.app,"","proxy"));
    connections.push({id:"game-flow",app:relay,gameName:apex.name,gameApp:apex.app,accelerator:"古怪加速器",network:"tcp",sourcePort:56789,destinationPort:3060,host:"",chain:["DIRECT"],download:4622000,upload:172400,rule:"SubRules"});
}
window.__TAURI_INTERNALS__={invoke:async(c,{req})=>{
    if(req.op==='apps')return apps;
    if(req.op==='options')return {autostart:false,verge:true,platform:"windows"};
    if(req.op==='mcpStatus')return {};
    const i=Math.min(tick++,59);
    return {...extra,policy,applied:true,online:true,linked:true,mode:'rule',version:'v1.19.35',guard:'保护待命 · 4 个应用',
    targets:['自动选择'],rev:1,warnings:[],fault:'',speed:[rates[i]*1048576,i===59?2023750:rates[Math.round(i*.55)]*(1.65+Math.sin(i)*.3)*1048576/10],
    totals:[2963566700,467278855],connections,connectionCount:connections.length,history:hosts,tabs:hosts,browsers:1,conflicts:[]}
}};
const standardInterval=window.setInterval;
window.setInterval=(f,n,...rest)=>n===1100 ? standardInterval(()=>{if(tick<60)f()},30) : standardInterval(f,n,...rest);
"""

if __name__ == '__main__':
    server = http.server.ThreadingHTTPServer(('127.0.0.1', 0), functools.partial(Quiet, directory=str(ROOT/'dist')))
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        with sync_playwright() as p:
            options = {'headless': True}
            if os.name == 'nt':
                options['channel'] = 'msedge'
            browser = p.chromium.launch(**options)
            page = browser.new_page(viewport={'width': 1280, 'height': 820}, device_scale_factor=1.25)
            page.set_default_timeout(6500)
            page.add_init_script(SAMPLE)
            url=f'http://127.0.0.1:{server.server_port}'
            tabs=[('游戏加速','games')]
            if '--games-only' not in sys.argv:
                page.goto(url)
                expect(page.get_by_text('12.8', exact=True)).to_be_visible()
                tabs=[('网络概览','dashboard'),('网站管理','sites')]+tabs
            for tab, filename in tabs:
                if filename=='games':
                    page.set_viewport_size({'width':1280,'height':1032})
                    page.goto(url+'/?games')
                    expect(page.get_by_text('12.8', exact=True)).to_be_visible()
                page.locator('nav').get_by_role('button',name=tab,exact=True).click()
                if filename=='sites':
                    page.locator('.gridRow').get_by_text('github.com',exact=True).click()
                page.mouse.move(3,3)
                page.wait_for_timeout(350)
                page.screenshot(path=str(ROOT/'docs'/(filename+'.png')))
            browser.close()
    finally:
        server.shutdown()
        server.server_close()
