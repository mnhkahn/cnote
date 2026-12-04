const {test}=require('node:test'),assert=require('node:assert/strict');
const {chromium,webkit}=require('playwright'),html=require('./editor-fixture.cjs')();

for(const [name,type]of [['Chromium',chromium],['WebKit',webkit]])test(name+' Reminders workspace and Command+7',async()=>{
 const browser=await type.launch({headless:true});
 try{
  const page=await browser.newPage({viewport:{width:1250,height:850}}),errors=[];
  page.on('pageerror',e=>errors.push(e.message));
  await page.setContent(`<script>
   window.messages=[];window.remItems=[];
   window.ipc={postMessage(raw){
    const m=JSON.parse(raw);messages.push(m);
    if(m.type==='workspace')cnoteTools.show(m.index);
    if(m.type==='tool_ready')setTimeout(()=>cnoteTools.receive({type:'tool_state',state:{}}),0);
    if(m.type!=='reminders')return;
    if(m.op==='list'||m.op==='sync'){
     setTimeout(()=>cnoteReminders.receive({request:m.request,data:{items:remItems,synced:m.op==='sync'}}),0);
    }else if(m.op==='save'){
     const item={
      id:m.id||'rem-'+(remItems.length+1),
      title:m.title,notes:m.notes||'',kind:m.kind,interval:m.interval||1,
      interval_unit:m.interval_unit||'minutes',weekdays:m.weekdays||[],
      day_of_month:m.day_of_month||null,month:m.month||null,time:m.time||'09:00',
      tz_offset_minutes:m.tz_offset_minutes||480,
      trigger_at:m.trigger_at||(Date.now()+3600000),
      snooze_until:null,enabled:m.enabled!==false,completed:false,
      last_triggered_at:null,created_at:Date.now(),updated_at:Date.now(),deleted:false
     };
     const idx=remItems.findIndex(x=>x.id===item.id);
     if(idx>=0)remItems[idx]=item;else remItems.push(item);
     setTimeout(()=>cnoteReminders.receive({request:m.request,data:{items:[...remItems],saved:item,syncing:true}}),0);
    }else if(m.op==='snooze'){
     const target=remItems.find(x=>x.id===m.id);
     if(target)target.snooze_until=Date.now()+(m.minutes||10)*60000;
     setTimeout(()=>cnoteReminders.receive({request:m.request,data:{items:[...remItems],syncing:true}}),0);
    }else if(m.op==='complete'){
     const target=remItems.find(x=>x.id===m.id);
     if(target)target.completed=true;
     setTimeout(()=>cnoteReminders.receive({request:m.request,data:{items:[...remItems],syncing:true}}),0);
    }else if(m.op==='delete'){
     remItems=remItems.filter(x=>x.id!==m.id);
     setTimeout(()=>cnoteReminders.receive({request:m.request,data:{items:[...remItems],syncing:true}}),0);
    }else if(m.op==='test_notify'){
     setTimeout(()=>cnoteReminders.receive({request:m.request,data:{notified:true}}),0);
    }
   }};
  </script>`+html);

  await page.evaluate(()=>cnoteReminders.account(true,'Test OneDrive'));
  await page.keyboard.press('Meta+7');
  await page.waitForSelector('#reminders-tool:not([hidden])');
  assert.equal(await page.locator('#reminders-tool').isVisible(),true);
  assert.equal(await page.locator('#drive-tool').isVisible(),false);

  // Create a one-time scheduled reminder
  await page.locator('#rem-new').click();
  await page.locator('#rem-title').fill('提交周报');
  await page.locator('#rem-notes').fill('发邮件给团队');
  await page.locator('[data-preset="30m"]').click();
  await page.locator('#rem-save').click();
  await page.waitForSelector('#rem-list .rem-card[data-id="rem-1"]');
  assert.equal(await page.locator('[data-id="rem-1"] .rem-title').textContent(),'提交周报');

  // Create a weekly recurring reminder
  await page.locator('#rem-new').click();
  await page.locator('#rem-title').fill('站会');
  await page.locator('#rem-kind').selectOption('weekly');
  await page.locator('#rem-time').fill('10:00');
  await page.locator('#rem-save').click();
  await page.waitForSelector('#rem-list .rem-card[data-id="rem-2"]');

  // Filter recurring tab
  await page.locator('.rem-tab[data-filter="recurring"]').click();
  assert.equal(await page.locator('#rem-list .rem-card').count(),1);
  assert.equal(await page.locator('#rem-list .rem-card .rem-title').textContent(),'站会');

  // Trigger in-app notification toast and snooze from toast
  await page.evaluate(()=>cnoteReminders.triggered({id:'rem-1',title:'提交周报',notes:'发邮件给团队',kind:'once',fired_at:Date.now()}));
  await page.waitForSelector('#rem-toast-host .rem-toast');
  await page.locator('#rem-toast-host .rem-toast button',{hasText:'10 分钟后'}).click();
  await page.waitForFunction(()=>messages.some(m=>m.type==='reminders'&&m.op==='snooze'&&m.id==='rem-1'));

  // Test push button
  await page.locator('#rem-test').click();
  await page.waitForFunction(()=>messages.some(m=>m.type==='reminders'&&m.op==='test_notify'));

  // Switch back to all and delete
  await page.locator('.rem-tab[data-filter="all"]').click();
  await page.locator('[data-id="rem-1"] button',{hasText:'删除'}).click();
  await page.waitForFunction(()=>!document.querySelector('[data-id="rem-1"]'));
  assert.deepEqual(errors,[]);
 }finally{
  await browser.close();
 }
});
