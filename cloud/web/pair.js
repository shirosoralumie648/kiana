const text = (zh,en) => document.documentElement.lang === 'en' ? en : zh;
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
    throw Error(r.status === 429 ? text("尝试过于频繁，请稍后再试。","Too many attempts. Try again later.") :
      r.status === 410 ? text("设备码已失效或使用过，请回到终端重新登录。","This code expired or was already used. Start a new sign-in from your terminal.") :
      r.status === 401 ? text("登录已过期，请重新登录。","Your session expired. Sign in again.") : text("核对失败，请检查设备码和网络。","Unable to verify the device. Check the code and your connection."));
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
      text("设备将保留登录状态，可访问账号、派工和云端服务。你可以在设备列表随时吊销。","The device will remain signed in and can use the account, dispatch, and cloud services. You can revoke it from the devices page.") :
      text("这是临时登录，终端结束时丢弃本机凭据。","This sign-in expires when the terminal closes.");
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
    status.textContent=approve ? text("已确认。请回到刚才的终端。","Approved. Return to your terminal.") : text("已拒绝本次登录。","Sign-in denied.");
    byId("done").hidden=false;
  } catch(error) { status.textContent=error.message; form.hidden=false; }
}
byId("approve").onclick=()=>decide(true);
byId("reject").onclick=()=>decide(false);
try {
  if ((await fetch("/api/auth/status")).ok) {
    form.hidden=false;
    status.textContent=text("设备码会在 3 分钟后过期。","Device codes expire after 3 minutes.");
    if (input.value) form.requestSubmit();
  } else {
    status.textContent=text("登录后才能确认设备。","Sign in to confirm the device.");
    byId("signin").hidden=false;
  }
} catch { status.textContent=text("无法连接账号服务，请检查网络后刷新。","Account service unavailable. Check your connection and refresh."); }

function localize() {
  const labels = [
    ['h1','登录一台设备','Sign in a device'], ['#signin','用 GitHub 登录','Sign in with GitHub'],
    ['label[for=code]','终端上显示的设备码','Code shown in your terminal'],
    ['#pair button','核对设备','Review device'], ['#reject','拒绝','Deny'],
    ['#approve','确认登录','Approve sign-in'], ['#done','打开工作台','Open console'],
    ['#review .warning','请只批准你刚刚在自己设备上发起、且验证码完全一致的请求。',
      'Approve only a request you started on your own device with the same code.']
  ];
  for (const [selector,zh,en] of labels) document.querySelector(selector).textContent = text(zh,en);
  document.title = text('确认登录设备 · Kiana','Review device sign-in · Kiana');
}
document.addEventListener('console-preferences',localize);
localize();
