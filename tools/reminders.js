'use strict';
(() => {
 const root=document.getElementById('reminders-tool');if(!root)return;
 root.innerHTML=`<div class="rem-heading"><div><h1>提醒</h1><p id="rem-account">定时与周期提醒 · 离线可用</p></div><div class="rem-toolbar"><button id="rem-new" class="primary">新建提醒</button><button id="rem-test" title="立即发送一条系统测试推送">测试推送</button><button id="rem-refresh" title="与 OneDrive 同步 ⌘R">同步</button><button id="rem-login">登录 OneDrive</button></div></div>
 <div class="rem-tabs" role="tablist" aria-label="提醒筛选"><button class="rem-tab" role="tab" data-filter="active" aria-selected="true">进行中 <span data-count="active">0</span></button><button class="rem-tab" role="tab" data-filter="recurring" aria-selected="false">周期提醒 <span data-count="recurring">0</span></button><button class="rem-tab" role="tab" data-filter="once" aria-selected="false">定时提醒 <span data-count="once">0</span></button><button class="rem-tab" role="tab" data-filter="completed" aria-selected="false">已完成 <span data-count="completed">0</span></button><button class="rem-tab" role="tab" data-filter="all" aria-selected="false">全部 <span data-count="all">0</span></button></div>
 <div id="rem-list" aria-label="提醒列表"></div>
 <p id="rem-status" role="status"></p>
 <dialog id="rem-dialog"><form id="rem-form" method="dialog"><h2 id="rem-dialog-title">新建提醒</h2>
  <div class="rem-field"><label for="rem-title">标题</label><input id="rem-title" type="text" maxlength="200" placeholder="例如：喝水、周会、还信用卡" required></div>
  <div class="rem-field"><label for="rem-notes">备注（可选）</label><textarea id="rem-notes" maxlength="2000" placeholder="补充说明或待办细节…"></textarea></div>
  <div class="rem-field"><label for="rem-kind">提醒类型</label><select id="rem-kind"><option value="once">定时提醒（单次）</option><option value="daily">每天重复</option><option value="weekly">每周重复</option><option value="monthly">每月重复</option><option value="yearly">每年重复</option><option value="interval">自定义间隔</option></select></div>
  <div id="rem-once-fields" class="rem-field"><label for="rem-datetime">提醒时间</label><input id="rem-datetime" type="datetime-local"><div class="rem-presets"><button type="button" data-preset="10m">10 分钟后</button><button type="button" data-preset="30m">30 分钟后</button><button type="button" data-preset="1h">1 小时后</button><button type="button" data-preset="tomorrow9">明天 09:00</button></div></div>
  <div id="rem-recurring-fields" class="rem-field" hidden>
   <div class="rem-row"><div class="rem-field"><label for="rem-interval" id="rem-interval-label">每隔</label><input id="rem-interval" type="number" min="1" max="3650" value="1"></div><div class="rem-field" id="rem-unit-wrap" hidden><label for="rem-unit">单位</label><select id="rem-unit"><option value="minutes">分钟</option><option value="hours">小时</option><option value="days">天</option></select></div><div class="rem-field" id="rem-time-wrap"><label for="rem-time">时间</label><input id="rem-time" type="time" value="09:00"></div></div>
   <div id="rem-weekly-wrap" class="rem-field" hidden><label>重复星期</label><div class="rem-weekdays" id="rem-weekdays"><button type="button" class="rem-wd" data-day="1" aria-pressed="false">一</button><button type="button" class="rem-wd" data-day="2" aria-pressed="false">二</button><button type="button" class="rem-wd" data-day="3" aria-pressed="false">三</button><button type="button" class="rem-wd" data-day="4" aria-pressed="false">四</button><button type="button" class="rem-wd" data-day="5" aria-pressed="false">五</button><button type="button" class="rem-wd" data-day="6" aria-pressed="false">六</button><button type="button" class="rem-wd" data-day="7" aria-pressed="false">日</button></div></div>
   <div id="rem-monthday-wrap" class="rem-row" hidden><div class="rem-field" id="rem-month-wrap" hidden><label for="rem-month">月份</label><input id="rem-month" type="number" min="1" max="12" value="1"></div><div class="rem-field"><label for="rem-day">日期（1-31）</label><input id="rem-day" type="number" min="1" max="31" value="1"></div></div>
  </div>
  <label style="display:flex;align-items:center;gap:8px;font-size:13px"><input id="rem-enabled" type="checkbox" checked> 启用此提醒</label>
  <p id="rem-dialog-error" class="rem-dialog-error" role="alert"></p>
  <div class="rem-dialog-actions"><button type="button" id="rem-cancel">取消</button><button type="submit" class="primary" id="rem-save">保存</button></div>
 </form></dialog>`;

 let toastHost=document.getElementById('rem-toast-host');
 if(!toastHost){toastHost=document.createElement('div');toastHost.id='rem-toast-host';toastHost.setAttribute('aria-live','polite');document.body.append(toastHost);}

 const $=id=>document.getElementById('rem-'+id),pending=new Map();
 const WEEKDAY_NAMES=['','一','二','三','四','五','六','日'];
 let serial=0,items=[],filter='active',authenticated=false,accountName='',editingId='',busy=false,loaded=false;

 function status(text,error=false){$('status').textContent=text;$('status').dataset.error=String(error);}
 function request(op,data={}){
  const id=++serial;
  return new Promise((resolve,reject)=>{
   pending.set(id,{resolve,reject});
   window.ipc.postMessage(JSON.stringify({type:'reminders',request:id,op,...data}));
  });
 }
 function receive(event){
  if(!event)return;
  if(event.data&&Array.isArray(event.data.items)){
   items=event.data.items;
   loaded=true;
   render();
  }
  const job=event.request!=null?pending.get(event.request):null;
  if(job){
   pending.delete(event.request);
   event.error?job.reject(Error(event.error)):job.resolve(event.data||{});
  }else if(event.error){
   status(event.error,true);
  }else if(event.data?.synced){
   status('已与 OneDrive 同步（Notes/reminders.json）');
  }
 }
 function account(value,name){
  const changed=authenticated!==value||accountName!==name;
  authenticated=Boolean(value);accountName=name||'';
  $('login').hidden=authenticated;
  $('account').textContent=authenticated?`${accountName} · 自动同步到 OneDrive（Notes/reminders.json）`:'本机模式 · 登录后自动同步到 OneDrive';
  if(changed&&loaded)refresh();
 }
 function pad(n){return String(n).padStart(2,'0');}
 function toDatetimeLocal(ms){
  const d=new Date(ms);
  return `${d.getFullYear()}-${pad(d.getMonth()+1)}-${pad(d.getDate())}T${pad(d.getHours())}:${pad(d.getMinutes())}`;
 }
 function formatTime(ms){
  if(!ms)return '—';
  const d=new Date(ms),now=new Date();
  const sameDay=d.getFullYear()===now.getFullYear()&&d.getMonth()===now.getMonth()&&d.getDate()===now.getDate();
  const tomorrow=new Date(now.getFullYear(),now.getMonth(),now.getDate()+1);
  const isTomorrow=d.getFullYear()===tomorrow.getFullYear()&&d.getMonth()===tomorrow.getMonth()&&d.getDate()===tomorrow.getDate();
  const hm=`${pad(d.getHours())}:${pad(d.getMinutes())}`;
  if(sameDay)return `今天 ${hm}`;
  if(isTomorrow)return `明天 ${hm}`;
  return `${d.getFullYear()}-${pad(d.getMonth()+1)}-${pad(d.getDate())} ${hm}`;
 }
 function formatCountdown(ms){
  const diff=ms-Date.now();
  if(diff<=0)return '即将提醒';
  const mins=Math.round(diff/60000);
  if(mins<60)return `${Math.max(1,mins)} 分钟后`;
  const hours=Math.floor(mins/60),remMins=mins%60;
  if(hours<24)return remMins?`${hours} 小时 ${remMins} 分钟后`:`${hours} 小时后`;
  const days=Math.floor(hours/24);
  return `${days} 天后`;
 }
 function describeRule(r){
  const n=Math.max(1,Number(r.interval)||1);
  if(r.kind==='once')return '定时提醒';
  if(r.kind==='daily')return n===1?`每天 ${r.time}`:`每 ${n} 天 ${r.time}`;
  if(r.kind==='weekly'){
   const days=(r.weekdays||[]).map(d=>WEEKDAY_NAMES[d]||'').filter(Boolean).join('、');
   return `${n===1?'每周':`每 ${n} 周`}${days?'周'+days:''} ${r.time}`.replace('每周周','每周');
  }
  if(r.kind==='monthly')return `${n===1?'每月':`每 ${n} 个月`} ${r.day_of_month||1} 日 ${r.time}`;
  if(r.kind==='yearly')return `${n===1?'每年':`每 ${n} 年`} ${r.month||1} 月 ${r.day_of_month||1} 日 ${r.time}`;
  if(r.kind==='interval'){
   const u={minutes:'分钟',hours:'小时',days:'天'}[r.interval_unit]||'分钟';
   return `每 ${n} ${u}`;
  }
  return '提醒';
 }
 function matchesFilter(r,name){
  if(name==='active')return r.enabled&&!r.completed;
  if(name==='recurring')return r.kind!=='once'&&!r.completed;
  if(name==='once')return r.kind==='once';
  if(name==='completed')return r.completed;
  return true;
 }
 function render(){
  for(const name of ['active','recurring','once','completed','all']){
   const badge=root.querySelector(`[data-count="${name}"]`);
   if(badge)badge.textContent=String(items.filter(r=>matchesFilter(r,name)).length);
   const tab=root.querySelector(`.rem-tab[data-filter="${name}"]`);
   if(tab)tab.setAttribute('aria-selected',String(filter===name));
  }
  const list=$('list');list.replaceChildren();
  const visible=items.filter(r=>matchesFilter(r,filter));
  if(!visible.length){
   const empty=document.createElement('div');empty.className='rem-empty';
   const p=document.createElement('p');
   p.textContent=items.length?'当前分组下没有提醒':'还没有提醒，点击「新建提醒」添加一个定时或周期提醒';
   empty.append(p);
   if(!items.length){
    const btn=document.createElement('button');btn.className='primary';btn.textContent='新建提醒';btn.onclick=()=>openEditor();empty.append(btn);
   }
   list.append(empty);
   return;
  }
  for(const r of visible){
   const card=document.createElement('div');
   card.className='rem-card'+(r.completed?' is-completed is-muted':!r.enabled?' is-muted':'');
   card.dataset.id=r.id;

   const main=document.createElement('div');main.className='rem-main';
   const toggle=document.createElement('input');toggle.type='checkbox';toggle.className='rem-toggle';
   toggle.checked=Boolean(r.enabled&&!r.completed);
   toggle.title=r.enabled?'停用提醒':'启用提醒';
   toggle.disabled=busy;
   toggle.onchange=()=>runAction(()=>request('toggle',{id:r.id,enabled:toggle.checked}),toggle.checked?'已启用提醒':'已暂停提醒');

   const body=document.createElement('div');body.className='rem-body';
   const titleRow=document.createElement('div');titleRow.className='rem-title-row';
   const title=document.createElement('span');title.className='rem-title';title.textContent=r.title;
   const badge=document.createElement('span');badge.className='rem-badge'+(r.kind!=='once'?' is-recurring':'');badge.textContent=describeRule(r);
   titleRow.append(title,badge);
   if(r.snooze_until){
    const sn=document.createElement('span');sn.className='rem-badge is-snoozed';sn.textContent='已推迟';titleRow.append(sn);
   }
   body.append(titleRow);
   if(r.notes){
    const notes=document.createElement('p');notes.className='rem-notes';notes.textContent=r.notes;body.append(notes);
   }
   const meta=document.createElement('div');meta.className='rem-meta';
   const due=document.createElement('span');due.className='rem-due';
   const dueMs=r.snooze_until||r.trigger_at;
   if(r.completed)due.textContent=`已完成 · 原定 ${formatTime(r.trigger_at)}`;
   else if(!r.enabled)due.textContent=`已暂停 · 下次 ${formatTime(dueMs)}`;
   else due.textContent=`下次：${formatTime(dueMs)}（${formatCountdown(dueMs)}）`;
   meta.append(due);
   if(r.last_triggered_at){
    const last=document.createElement('span');last.textContent=`上次提醒：${formatTime(r.last_triggered_at)}`;meta.append(last);
   }
   body.append(meta);
   main.append(toggle,body);

   const actions=document.createElement('div');actions.className='rem-actions';
   if(!r.completed&&r.enabled){
    const snooze=document.createElement('button');snooze.textContent='+10分钟';snooze.title='推迟 10 分钟提醒';snooze.disabled=busy;
    snooze.onclick=()=>runAction(()=>request('snooze',{id:r.id,minutes:10}),'已推迟 10 分钟');
    const done=document.createElement('button');done.textContent=r.kind==='once'?'完成':'跳过本次';done.disabled=busy;
    done.onclick=()=>runAction(()=>request('complete',{id:r.id}),r.kind==='once'?'已标记完成':'已跳过本次并更新下次提醒');
    actions.append(snooze,done);
   }
   const edit=document.createElement('button');edit.textContent='编辑';edit.disabled=busy;
   edit.onclick=()=>openEditor(r);
   const del=document.createElement('button');del.textContent='删除';del.disabled=busy;
   del.onclick=()=>runAction(()=>request('delete',{id:r.id}),'已删除提醒');
   actions.append(edit,del);

   card.append(main,actions);
   list.append(card);
  }
 }
 async function runAction(fn,okMessage){
  if(busy)return;
  busy=true;render();
  try{
   const data=await fn();
   status(data.syncing?`${okMessage} · 正在同步到 OneDrive…`:okMessage);
  }catch(error){
   status(error.message,true);
  }finally{
   busy=false;render();
  }
 }
 function updateDialogFields(){
  const kind=$('kind').value;
  $('once-fields').hidden=kind!=='once';
  $('recurring-fields').hidden=kind==='once';
  $('unit-wrap').hidden=kind!=='interval';
  $('time-wrap').hidden=kind==='interval';
  $('weekly-wrap').hidden=kind!=='weekly';
  $('monthday-wrap').hidden=kind!=='monthly'&&kind!=='yearly';
  $('month-wrap').hidden=kind!=='yearly';
  $('interval-label').textContent={daily:'每隔（天）',weekly:'每隔（周）',monthly:'每隔（月）',yearly:'每隔（年）',interval:'每隔'}[kind]||'每隔';
 }
 function setWeekdays(days){
  const set=new Set(days);
  for(const btn of $('weekdays').querySelectorAll('.rem-wd')){
   btn.setAttribute('aria-pressed',String(set.has(Number(btn.dataset.day))));
  }
 }
 function selectedWeekdays(){
  return [...$('weekdays').querySelectorAll('.rem-wd[aria-pressed="true"]')].map(b=>Number(b.dataset.day));
 }
 function openEditor(r=null){
  editingId=r?r.id:'';
  $('dialog-title').textContent=r?'编辑提醒':'新建提醒';
  $('dialog-error').textContent='';
  $('title').value=r?r.title:'';
  $('notes').value=r?(r.notes||''):'';
  $('kind').value=r?r.kind:'once';
  const now=new Date();
  const defaultOnce=r&&r.trigger_at?r.trigger_at:Date.now()+30*60000;
  $('datetime').value=toDatetimeLocal(defaultOnce);
  $('interval').value=String(r?r.interval||1:1);
  $('unit').value=r&&r.interval_unit?r.interval_unit:'minutes';
  $('time').value=r&&r.time?r.time:'09:00';
  const todayWd=((now.getDay()+6)%7)+1;
  setWeekdays(r&&Array.isArray(r.weekdays)&&r.weekdays.length?r.weekdays:[todayWd]);
  $('month').value=String(r&&r.month?r.month:now.getMonth()+1);
  $('day').value=String(r&&r.day_of_month?r.day_of_month:now.getDate());
  $('enabled').checked=r?Boolean(r.enabled):true;
  updateDialogFields();
  $('dialog').showModal();
  $('title').focus();
 }
 async function refresh(){
  status(authenticated?'正在从 OneDrive 同步提醒…':'正在读取本机提醒…');
  try{
   const data=await request(authenticated?'sync':'list');
   status(authenticated&&data.synced?'已与 OneDrive 同步（Notes/reminders.json）':`共 ${items.length} 条提醒 · 本机保存`);
  }catch(error){
   status(error.message,true);
  }
 }
 function show(){
  if(!loaded){
   request('list').then(()=>{if(authenticated)refresh();else status(`共 ${items.length} 条提醒 · 登录后自动同步到 OneDrive`);}).catch(e=>status(e.message,true));
  }else{
   render();
  }
 }
 function triggered(item){
  if(!item)return;
  const toast=document.createElement('div');toast.className='rem-toast';toast.dataset.reminderId=item.id||'';
  const head=document.createElement('div');head.className='rem-toast-head';
  head.innerHTML='<i class="bi bi-bell"></i>';
  const title=document.createElement('span');title.textContent=`提醒：${item.title||''}`;
  head.append(title);
  toast.append(head);
  if(item.notes){
   const notes=document.createElement('p');notes.className='rem-toast-notes';notes.textContent=item.notes;toast.append(notes);
  }
  const actions=document.createElement('div');actions.className='rem-toast-actions';
  const view=document.createElement('button');view.textContent='查看';
  view.onclick=()=>{toast.remove();window.ipc.postMessage(JSON.stringify({type:'workspace',index:6}));};
  const snooze=document.createElement('button');snooze.textContent='10 分钟后';
  snooze.onclick=()=>{toast.remove();if(item.id)request('snooze',{id:item.id,minutes:10}).catch(()=>{});};
  const dismiss=document.createElement('button');dismiss.className='primary';dismiss.textContent='知道了';
  dismiss.onclick=()=>toast.remove();
  actions.append(view,snooze,dismiss);
  toast.append(actions);
  toastHost.append(toast);
  setTimeout(()=>{if(toast.isConnected)toast.remove();},60000);
 }

 $('new').onclick=()=>openEditor();
 $('refresh').onclick=refresh;
 $('login').onclick=()=>window.cnote.action('login');
 $('test').onclick=()=>runAction(()=>request('test_notify'),'已发送测试推送（请在系统通知中心查看）');
 $('kind').onchange=updateDialogFields;
 $('cancel').onclick=()=>$('dialog').close('cancel');
 $('weekdays').onclick=event=>{
  const btn=event.target.closest('.rem-wd');if(!btn)return;
  btn.setAttribute('aria-pressed',String(btn.getAttribute('aria-pressed')!=='true'));
 };
 root.querySelector('.rem-presets').onclick=event=>{
  const btn=event.target.closest('[data-preset]');if(!btn)return;
  const p=btn.dataset.preset;
  let target=Date.now();
  if(p==='10m')target+=10*60000;
  else if(p==='30m')target+=30*60000;
  else if(p==='1h')target+=60*60000;
  else if(p==='tomorrow9'){const d=new Date();d.setDate(d.getDate()+1);d.setHours(9,0,0,0);target=d.getTime();}
  $('datetime').value=toDatetimeLocal(target);
 };
 root.querySelector('.rem-tabs').onclick=event=>{
  const tab=event.target.closest('.rem-tab');if(!tab)return;
  filter=tab.dataset.filter;render();
 };
 $('form').onsubmit=async event=>{
  event.preventDefault();
  $('dialog-error').textContent='';
  const kind=$('kind').value;
  const payload={
   id:editingId||undefined,
   title:$('title').value.trim(),
   notes:$('notes').value.trim(),
   kind,
   interval:Number($('interval').value)||1,
   interval_unit:$('unit').value,
   weekdays:selectedWeekdays(),
   month:Number($('month').value)||1,
   day_of_month:Number($('day').value)||1,
   time:$('time').value||'09:00',
   tz_offset_minutes:-new Date().getTimezoneOffset(),
   enabled:$('enabled').checked,
  };
  if(kind==='once'){
   const parsed=new Date($('datetime').value).getTime();
   if(!Number.isFinite(parsed)){$('dialog-error').textContent='请选择有效的提醒日期和时间';return;}
   payload.trigger_at=parsed;
  }
  if(kind==='weekly'&&!payload.weekdays.length){$('dialog-error').textContent='请至少选择一个星期';return;}
  try{
   const data=await request('save',payload);
   $('dialog').close('ok');
   status(data.syncing?'已保存提醒 · 正在同步到 OneDrive…':'已保存提醒到本机');
  }catch(error){
   $('dialog-error').textContent=error.message;
  }
 };

 // Refresh relative countdown labels every 30s while visible.
 setInterval(()=>{if(window.cnoteTools?.workspace===6&&!$('dialog').open)render();},30000);

 window.cnoteReminders={show,refresh,receive,account,triggered};
})();
