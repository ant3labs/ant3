'use strict';
let workspaceCatalog=null,workspacePublications=null,workspaceLoadError='',workspaceLoading=false;
async function loadWorkspaces(){
 if(workspaceLoading)return;workspaceLoading=true;workspaceLoadError='';
 try{[workspaceCatalog,workspacePublications]=await Promise.all([api('/api/v1/workspaces'),api('/api/v1/workspace-artifacts')]);}
 catch(error){workspaceLoadError=error.message;}
 finally{workspaceLoading=false;if(['deliveries','workspaces','researcher'].includes(page()))render();}
}
function deliveryReviewLabel(task){
 if(task.review_state==='accepted')return badge('accepted','已交付');
 if(task.review_state==='pending')return badge('awaiting-review','等你验收');
 const audits=task.audits||[],latest=audits[audits.length-1];
 if(latest?.state==='passed')return badge('good','质检通过');
 if(latest?.state==='changes-requested')return badge('neutral','质检退回');
 if(latest?.state==='inconclusive')return badge('neutral','质检证据不足');
 return badge('neutral','已完成');
}
let deliveriesTab='works';
function deliveriesPage(){
 if(!workspaceCatalog&&!workspaceLoading&&!workspaceLoadError)queueMicrotask(loadWorkspaces);
 const tasks=data.board?.tasks||[],artifacts=workspacePublications?.artifacts||[];
 const delivered=tasks.filter(t=>t.state==='completed');
 const worksBody=delivered.length?table(['工作','产出者','质检与验收','被参考','操作'],delivered.map(t=>`<tr><td><div class="primary-text wrap">${esc(t.title)}</div>${t.parent_id?'<div class="secondary-text">子任务</div>':''}</td><td>${esc(t.preset_name||'未记录')}</td><td>${deliveryReviewLabel(t)}</td><td>${Number(t.reuse_count)>0?`被参考 ${Number(t.reuse_count)} 次`:'<span class="hint">—</span>'}</td><td><a class="text-button" href="/board/${esc(t.id)}">查看成果 ↗</a></td></tr>`)):empty('还没有完成的成果','群体交付第一项工作后，成果会汇集在这里。',button('发布任务','board-publish',true));
 const filesBody=!workspacePublications&&workspaceLoading?'<div class="loading">正在读取共享文件快照…</div>':artifacts.length?table(['名称 / 格式','来源','状态 / 大小','操作'],artifacts.map(a=>`<tr><td><div class="primary-text wrap">${esc(a.name)}</div><div class="secondary-text">${a.kind==='json'?'结构化数据':'文件快照'}${a.path?` ${esc(a.path)}`:''}</div></td><td class="mono wrap">${esc(short(a.instance_id))}<div class="secondary-text">运行 <a href="/researcher">${esc(short(a.run_id))}</a></div></td><td>${badge(a.source_state)}<div class="secondary-text">${a.bytes.toLocaleString()} B</div></td><td>${button('查看快照','workspace-artifact',false,`data-id="${esc(a.id)}"`)}</td></tr>`)):empty('尚无共享文件产物','成员发布文件或结构化数据后，同伴可读取固定快照，你也可在这里下载。');
 return head('成果库', button(workspaceLoading?'正在刷新…':'刷新','workspace-refresh',false,workspaceLoading?'disabled':''))+
 (workspaceLoadError?`<div class="callout" role="alert">${esc(workspaceLoadError)}。${button('重试','workspace-refresh')}</div>`:'')+
 tabBar('deliveries-tab',[['works',`工作成果 ${delivered.length}`],['files',`共享文件 ${artifacts.length}`]],deliveriesTab)+
 `<div class="page-tab">${tabPanel(deliveriesTab==='files'?filesBody:worksBody,true)}</div>`;
}
function deliveriesPrivateFiles(){
  return `${workspaceCatalog&&!workspaceCatalog.configured?'<div class="callout">文件工作区尚未配置。重启本地服务后使用数据目录下的 workspaces 文件夹。</div>':''}${!workspaceCatalog?'<div class="loading">正在读取实例文件目录…</div>':(workspaceCatalog.instances||[]).length?table(['Agent / Preset','运行状态','已发布快照','操作'],workspaceCatalog.instances.map(a=>`<tr><td><div class="primary-text">${esc(a.preset_name)}</div><div class="secondary-text mono">${esc(short(a.id))}</div></td><td>${badge(a.state)}</td><td>${a.artifact_count}</td><td>${button('浏览文件','workspace-open',false,`data-id="${esc(a.id)}"`)}</td></tr>`)):empty('还没有实例','从 Preset 创建 Agent 后，绑定 platform.workspace 即可使用文件工具。')}`;
}
// 兼容旧入口名。
function workspacePage(){return deliveriesPage();}
async function workspaceOpen(id,path=''){
 const request=++inspectionRequest;
 const listing=await api(`/api/v1/agent-instances/${encodeURIComponent(id)}/workspace?path=${encodeURIComponent(path)}`);
 if(request!==inspectionRequest)return;
 const parent=path.split('/').filter(Boolean).slice(0,-1).join('/');
 openModal(path||'实例文件工作区',`<p class="hint"><span class="mono">${esc(id)}</span> 相对路径 <span class="mono">${esc(path||'/')}</span></p><div class="inspector-actions">${path?button('上一级','workspace-directory',false,`data-id="${esc(id)}" data-path="${esc(parent)}"`):''}${button('刷新目录','workspace-directory',false,`data-id="${esc(id)}" data-path="${esc(path)}"`)}</div>${listing.entries.length?table(['名称','类型','大小','操作'],listing.entries.map(e=>`<tr><td class="wrap">${esc(e.name)}</td><td>${({directory:'文件夹',file:'文件',symlink:'符号链接'})[e.kind]||esc(e.kind)}</td><td>${e.kind==='directory'?'—':`${e.bytes.toLocaleString()} B`}</td><td>${e.kind==='directory'?button('打开文件夹','workspace-directory',false,`data-id="${esc(id)}" data-path="${esc(e.path)}"`):e.readable?button('查看文件','workspace-file',false,`data-id="${esc(id)}" data-path="${esc(e.path)}"`):'<span class="hint">无法预览</span>'}</td></tr>`)):empty('此目录尚无文件','绑定 platform.workspace 的 Agent 可以创建文件和子目录。')}${listing.truncated?'<p class="hint">仅显示前 200 项，请进入具体子目录查看。</p>':''}`,'私有实例文件');
}
async function workspaceFile(id,path){
 const request=++inspectionRequest;
 const file=await api(`/api/v1/agent-instances/${encodeURIComponent(id)}/workspace/file?path=${encodeURIComponent(path)}`);
 if(request!==inspectionRequest)return;
 openModal(path,`<p class="hint">当前文件内容 ${file.bytes.toLocaleString()} B 尚未发布为共享快照</p><div class="output">${esc(file.content)}</div>`,'实例文件');
}
async function workspaceArtifactDetail(id){
 const request=++inspectionRequest;
 const a=await api(`/api/v1/workspace-artifacts/${encodeURIComponent(id)}`);
 if(request!==inspectionRequest)return;
 const content = a.kind === 'binary' ? '' : `<div class="output">${esc(a.content)}</div>`;
 openModal(a.name,`<div class="inspector-summary"><div><span>内容格式</span><strong>${a.kind==='json'?'结构化 JSON':'文件快照'}</strong></div><div><span>完整性</span><strong>${a.integrity_verified?'摘要匹配':'摘要不匹配'}</strong></div><div><span>大小</span><strong>${a.bytes.toLocaleString()} B</strong></div></div><p>来源 ${badge(a.source_state)}</p><div class="inspector-actions">${button('检查来源 Run','run-detail',false,`data-id="${esc(a.run_id)}"`)}${button('下载原文','workspace-download',false,`data-id="${esc(id)}"`)}</div>${content}`,'不可变共享文件');
}
async function workspaceAction(action,element){
 const id=element.dataset.id;if(action==='workspace-refresh'){await loadWorkspaces();return true;}
 if(action==='workspace-open'||action==='workspace-directory'){await workspaceOpen(id,element.dataset.path||'');return true;}
 if(action==='workspace-file'){await workspaceFile(id,element.dataset.path);return true;}
 if(action==='workspace-artifact'){await workspaceArtifactDetail(id);return true;}
 if(action==='workspace-download'){
  const a=await api(`/api/v1/workspace-artifacts/${encodeURIComponent(id)}`);if(!a.integrity_verified)throw new Error('内容摘要不匹配，已停止下载。');
  let file;
  if(a.kind==='binary'){
   const response=await fetch(`/api/v1/workspace-artifacts/${encodeURIComponent(id)}?download=true`,{credentials:'same-origin'});
   if(!response.ok)throw new Error(`HTTP ${response.status}`);
   file=await response.blob();
  }else{
   file=new Blob([a.content],{type:a.media_type});
  }
  const url=URL.createObjectURL(file),link=document.createElement('a');link.href=url;link.download=a.kind==='json'?`${a.name}.json`:a.path?.split('/').pop()||a.name;link.click();setTimeout(()=>URL.revokeObjectURL(url),1000);return true;
 }
 return false;
}
