const byId = id => document.getElementById(id);
const code = new URL(location.href).searchParams.get("user_code");
const status = byId("status");
const form = byId("pair");
const input = byId("code");
let pending;
if (/^KIAN-[0-9]{6}$/.test(code)) {
  input.value = code;
  byId("signin").href += "?user_code=" + code;
  history.replaceState(null,"","/pair");
}
async function post(action, data) {
  const r = await fetch("/api/auth/device/" + action, {
    method: "POST", headers: {"Content-Type":"application/json"},
    body: JSON.stringify(data)
  });
  if (!r.ok) {
    if (r.status === 401) byId("signin").hidden = false;
    throw Error(r.status === 429 ? "尝试过于频繁，请稍后再试。" :
      r.status === 410 ? "设备码已失效或使用过，请回到终端重新登录。" :
      r.status === 401 ? "登录已过期，请重新登录。" : "核对失败，请检查设备码和网络。");
  }
  return r.json();
}
input.addEventListener("input", () => { input.value=input.value.trim().toUpperCase(); });
form.addEventListener("submit", async e => {
  e.preventDefault();
  const user_code = input.value;
  form.hidden = true;
  try {
    const d = await post("inspect", {user_code});
    pending = {user_code,id:d.id};
    status.textContent = user_code;
    byId("device").textContent = d.name + " · " + d.os;
    byId("detail").textContent = d.persistent ?
      "设备将保留登录状态，可访问账号、派工和云端服务。你可以在设备列表随时吊销。" :
      "这是临时登录，终端结束时丢弃本机凭据。";
    byId("review").hidden=false;
  } catch (error) {
    form.hidden=false;
    status.textContent=error.message;
  }
});
async function decide(approve) {
  if (!pending) return;
  const d = pending;
  pending=undefined;
  byId("review").hidden=true;
  try {
    await post("decision", {...d,approve});
    status.textContent=approve ? "已确认。请回到刚才的终端。" : "已拒绝本次登录。";
    byId("done").hidden=false;
  } catch(error) { status.textContent=error.message; form.hidden=false; }
}
byId("approve").onclick=()=>decide(true);
byId("reject").onclick=()=>decide(false);
try {
  if ((await fetch("/api/auth/status")).ok) {
    form.hidden=false;
    status.textContent="设备码会在 3 分钟后过期。";
    if (input.value) form.requestSubmit();
  } else {
    status.textContent="登录后才能确认设备。";
    byId("signin").hidden=false;
  }
} catch { status.textContent="无法连接账号服务，请检查网络后刷新。"; }
