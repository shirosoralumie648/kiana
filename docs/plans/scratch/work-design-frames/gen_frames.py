import unicodedata
def w(s):
    return sum(2 if unicodedata.east_asian_width(c) in 'WF' else 1 for c in s)
def pad(s, n):
    d = n - w(s)
    return s + ' ' * max(0, d)
def frame(title, lines, width=118, left=2, right=2):
    inner = width - 2
    out = []
    head = '┌ ' + title + ' '
    out.append(head + '─' * (width - w(head) - 1) + '┐')
    for ln in lines:
        if ln == '---':
            out.append('├' + '─' * inner + '┤')
            continue
        s = ' ' * (left - 1) + ln
        out.append('│' + pad(s, inner) + '│')
    out.append('└' + '─' * inner + '┘')
    return '\n'.join(out)

A = frame('Kiana · Workbench 120×40', [
 'WORK  w-8f3a  迁移计费结算到 v2        RUNNING  ·  L2 回执 Partial  ·  L3 验收 Unverified  ·  待你 1',
 'PM 主线 3/7 节点  ·  Worker 2/3  ·  Sub-PM 0/1  ·  预算 62%  ·  事实 41 / 待复核 2  ·  收件箱 3',
 '---',
 '工作 (4)               会话 / 时间线                                          义务与证据',
 '● w-8f3a 计费 v2       你  09:12  把退款路径也纳入，别改对外 API                待你: 审批 1  问题 0',
 '○ w-71c2 文档站        PM  09:13  决策 D-14  先迁移结算，再退款；理由…           阻塞: 1',
 '○ w-55de 数据修复      09:20  Worker W1  完成 3/5 文件 · 证据 e-91f2              预算 62% ██████░░░░',
 '+ 新建                 09:24  PM  复核回执: Partial，缺回归证据 → 追加 W2          Compile 12.4k tok',
 '                       09:31  Worker W2  运行中 … 5 分钟无输出（不是失败）       证据 e-91f2 [展开]',
 '收件箱 3                                                                        事实 f-3 待复核 [看]',
 '! 审批 a-77  剩余 4:12  10:02  PM  等待 W2 回执；未提交验收                        Sub-PM: 无',
 '? 问题 q-12  剩余 无      ── 输入（Enter 发送 / Ctrl+J 换行）──────────────────',
 '✓ 回执 rc-30  Partial   > _',
 '---',
 'F2 工作台   F4 收件箱   F5 审批   F6 证据   F7 预算   F8 事实   F9 Sub-PM   ? 帮助   Esc 关闭覆盖层',
], width=118)

B = frame('Kiana Work · 80×24', [
 'w-8f3a 计费 v2 · RUNNING · 预算 62% · 待你 1 · 箱 3',
 'L2 回执 Partial · L3 验收 Unverified',
 '---',
 '你  09:12  把退款路径也纳入，别改对外 API',
 'PM  09:13  决策 D-14 先迁移结算再退款（理由: …）',
 'W1  09:20  完成 3/5 文件 · 证据 e-91f2',
 'PM  09:24  回执 Partial，缺回归证据 → 追加 W2',
 'W2  09:31  运行中（5 分钟无输出，不是失败）',
 'PM  10:02  等待 W2 回执；未提交验收',
 '',
 '── 需要你 ──────────────────────────────────────────────',
 '! a-77 审批 写 billing/settle.rs  剩余 4:12  [a]允许 [d]拒绝 [v]绑定',
 '? q-12 问题 验收标准 2 与 3 冲突     [1][2][3] 回答 [l]稍后',
 '---',
 '── 输入 ────────────────────────────────────────────────',
 '> _',
 '---',
 'F2 工作台  F4 收件箱(3)  F5 审批(1)  ? 帮助  Esc 关闭',
], width=78)

C = frame('Kiana 60×20 最小模式', [
 'w-8f3a 计费 v2',
 'RUNNING · L2 Partial · L3 Unverified',
 '预算62% · 待你1 · 箱3',
 '---',
 '[1] 会话',
 '你 退款路径也纳入，别改 API',
 'PM 决策 D-14 先结算后退款',
 'W1 3/5 文件 · e-91f2',
 'PM 回执 Partial → W2',
 'W2 运行中（无输出≠失败）',
 '',
 '> _',
 '---',
 '1会话 2工作 3箱 4审批 5证据 ?帮助',
], width=60)

D = frame('收件箱 + ReturnView（F4，120×40）', [
 '收件箱 · 3 项 · 服务端排序: waiting_on_user, open_obligations, last_activity, work_id',
 '---',
 '! a-77  审批  写 src/billing/*.rs      剩余 4:12   阻塞    w-8f3a   [a]允许 [d]拒绝 [v]绑定',
 '? q-12  问题  验收标准 2 与 3 冲突      剩余 无      阻塞    w-8f3a   [1][2][3] 回答 [l]稍后',
 '✓ rc-30 回执  W3 文档站修复完成         Partial      非阻塞  w-71c2   [r]看回执 [o]看证据',
 '· m-5   记忆候选 项目约定：结算测试用 nextest  非阻塞 w-8f3a  [y]接受 [n]拒绝 [e]编辑',
 '---',
 'ReturnView（回到终端时）',
 '继续  w-71c2 文档站      未完成义务 2 · 最后活动 2 小时前 · 预算 18%',
 '改道  输入新指令，不切换 Work',
 '关闭  w-55de 数据修复    已完成但未验收 · 关闭需说明',
 '[Enter] 继续   [n] 新建   [c] 关闭并说明   [Esc] 稍后再说',
], width=118)

E = frame('审批卡 a-77（覆盖层，120×40）', [
 '审批 a-77 · 写文件 · 剩余 04:12',
 '---',
 'Work w-8f3a 计费 v2  ·  Run r-21  ·  Tool call tc-9  ·  发起 09:31',
 '请求: 写入 crates/billing/src/settle.rs（覆盖 42 行）',
 '可逆性: 可回滚（snapshot snap-3） · 影响: 本地仓库 · 网络: 无',
 '绑定: policy p-7 rev 12 · grant g-2 (once) · executor exec-1 · 过期 10:00',
 '预览: - old_settle()  + new_settle()          [v] 展开完整 diff / 绑定 16 字段',
 '风险: 中  ·  PM 理由: 迁移收尾，需改结算入口',
 'SecretUse: 无',
 '---',
 '[a] 允许一次    [A] 本 Work 内允许（二次确认）    [d] 拒绝    [s] 暂停 Work',
 '决策只在此处生效；其他端已决策时显示冲突，不覆盖。',
], width=118)

F = frame('回执 rc-31 + 证据展开（120×40）', [
 'Receipt rc-31 · W2 · Partial（回执不是验收）',
 '---',
 '结论: 结算入口已迁移，退款路径未覆盖；回归仅 3/5 通过',
 '变更: 4 文件 +212 −87 · 工作树提交 3f2a1c（未推送）',
 '证据: [e-91f2] 测试日志 12.4KB   [e-91f3] diff   [e-91f4] 命令记录',
 '未知: 退款路径的幂等性未验证（Unverified）',
 '适用版本: graph_rev 7 · hash 9c1e · fact f-3 rev 4',
 '▼ e-91f2（已展开 · 读取第 1/3 层）',
 '   12:01 cargo nextest -p billing ... 3 passed; 2 failed',
 '   failed: refund_is_idempotent, refund_rolls_back',
 '   来源: content-addressed sha256:91f2… · 采集 09:22 · 只读',
 '---',
 '操作: [o] 打开证据  [c] 复制定位  [r] 请求重验  [x] 标记不可用（需理由）',
 '验收: Verdict Unverified · Gate StaySubmitted · 不显示“完成”',
], width=118)

open('/tmp/kplan/work-design/frames.txt','w').write('\n\n'.join([A,B,C,D,E,F])+'\n')
print('\n\n'.join([A,B,C,D,E,F]))
