# 如何找出可用于 Kiana 的 Agent 研究

我们要回答三个问题。个人管家在什么情况下应当先澄清？什么时候值得引入现场 PM？执行者说“完成”之后，怎样知道上次的检查仍然有效？从[产品工作方式](../product/personal-agent-operating-model.md)进入这些问题，从[研究与实现对照](research-agent-work.md)回到代码。

两套目录可以分别检索。arXiv 侧有 **20,420 个候选编号**，DBLP 侧有 **9,456 条会议和期刊记录**。两者有重叠，不能相加得出论文总数。从[补充选读](research-agent-work.md#从会议论文补查的四个问题)可以看到具体的设计判断。

## 预印本检索

2026 年 12 月 14 日，用 [arXiv 检索接口](https://info.arxiv.org/help/api/user-manual.html)按首次提交时间检索。日期从 2022 年 1 月 1 日至 2026 年 12 月 14 日，当日仅含采集时已被收录的条目。每条保留 arXiv 编号、版本、日期、题名、摘要和学科，用不带版本后缀的编号去重。

| 首次提交年份 | 关键词命中 | 选读补入 | 合并后 |
| --- | ---: | ---: | ---: |
| 2022 | 28 | 1 | 29 |
| 2023 | 365 | 4 | 369 |
| 2024 | 1,578 | 1 | 1,579 |
| 2025 | 4,770 | 4 | 4,774 |
| 2026 截至采集时 | 13,654 | 15 | 13,669 |
| 合计 | **20,395** | **25** | **20,420** |

- **机器筛选**覆盖以上候选的英文题名和摘要。论文有可能只在背景或基线中提到 Agent。年份之间术语和预印本覆盖范围都在变化，不能直接用命中数估计整个领域的增长。
- **逐篇选读**见[88 篇索引](agent-paper-index.md)。其中 63 篇被关键词命中，25 篇通过已知编号补入。该清单偏向 Kiana 关心的问题，不能据此估计全领域召回率。每篇都核对了本机 PDF 的版本，阅读深度见索引。未批量下载所有候选的全文。
- **实现**另有[代码映射](research-agent-work.md)和[本机测试](../12-validation.md#个人工作台和独立-agent-的本机验证)。例如，一条个人记忆在用户问答时可能有用，但发给项目之前需要重新判断。可以直接检查[私人委托草稿](../../../crates/kiana-session/src/agent_session/personal_pm/brief.rs)和[浏览器测试](../../../scripts/test_personal_desk_web.mjs)。

## 检索方法与边界

[采集与检索脚本](../../../scripts/agent_research.py)对两组条件取并集。第一组要求标题涉及 Agent、工具、上下文、程序修复、长期记忆或个人助理等术语，摘要也要涉及语言模型等相关词。第二组按特定短语补充编程、个人与语言智能体以及常用基准。完整检索式、首次提交年份、关键词未命中的选读编号和两份结果的 SHA-256 见[查询快照](agent-survey-20261214.json)。

每个时间区间独立分页，每页至多 500 条。查验起点、日期、总数、重复编号和本地缓存摘要。发现分页变化时停止报告，防止把半份结果当成完整样本。复核时可在新的缓存目录运行，保留原快照。论文修订、撤稿、索引更新和新发布都会使再次联网检索的结果发生变化。预印本检索仍会漏掉未使用目标术语的工作、只在正文中涉及相关机制的研究和没有 arXiv 条目的出版物。

## 补查会议和期刊

[DBLP 2026 年 12 月 1 日 XML 快照](https://drops.dagstuhl.de/entities/artifact/10.4230/dblp.xml.2026-12-01)由 Dagstuhl 按 CC0 发布。[补充脚本](../../../scripts/agent_publications.py)校验压缩文件后逐条解析。保留发表年份在 2022 至 2026、有题名和会刊名的 `inproceedings` 和 `article`，排除 CoRR 与标记为 `informal` 的条目。这一步留下 2,015,499 条可检索记录。记录类型不保证经过同行评审，还可能包括短文、海报、专题说明和研讨会综述。

| 发表年份 | 会议论文集 | 期刊类 | 两类合计 | 其中有 arXiv 同题名 |
| --- | ---: | ---: | ---: | ---: |
| 2022 | 201 | 103 | 304 | 10 |
| 2023 | 304 | 103 | 407 | 67 |
| 2024 | 864 | 144 | 1,008 | 464 |
| 2025 | 2,493 | 527 | 3,020 | 1,380 |
| 2026 截至快照 | 3,457 | 1,260 | 4,717 | 1,929 |
| 合计 | **7,319** | **2,137** | **9,456** | **3,850** |

DBLP 没有提供摘要。这里单用题名检索，命中 7,797 条。条件是直接出现编程助理等目标术语，或模型术语与工具、记忆等机制同时出现，或 Agent 与委派、协调等管理术语同时出现。再独立比对 arXiv 候选题名，补入关键词没命中的 1,659 条。按 DBLP 编号保留条目，其中 7,707 条提取到了 DOI。完整检索式和数据摘要见[会刊快照](agent-publications-20261201.json)。

**同题名是核对线索。** 比对用 Unicode NFKC、统一大小写、折叠空白并去掉末尾一个英文句点。保留其他符号以区分 C 和 C++ 等题名。9,456 条记录包含 9,434 个规范化题名。3,850 条同题名记录中，有两条各对应两个 arXiv 编号，页面同时展示，不自动合并。其余 5,606 条涉及 5,593 个未匹配题名。作者改题、快照日期差异、不同版次和主题误命中都会影响这些数字。没有根据未匹配数估计新增论文数或总召回率。

## 离线目录怎样用

- 打开 `dist/kiana-desk-local/kiana-agent-papers-2026-12-14.html`，按 arXiv 题名、编号、首次提交年份和是否收录选读筛选。主题取自题名和摘要。
- 打开 `dist/kiana-desk-local/kiana-agent-publications-2026-12-01.html`，按发表年份、会刊、类型、DOI 或同题名情况筛选。试选“未匹配题名”，搜索 `DeMAC`。主题仅取自题名。
- 选多个主题时，结果须同时命中。两页都不含全文或摘要，直接打开和筛选不联网。点击题名、DOI 或 arXiv 编号时才会访问相应站点。

下表是 arXiv 目录内的统计。

| 产品问题 | 脚本参数 | 合并后命中 |
| --- | --- | ---: |
| 如何让执行 Agent 在失败后修正 | `execution` | 867 |
| 如何处理仓库任务、补丁与工程验收 | `engineering` | 2,995 |
| 如何理解用户偏好与需要澄清的地方 | `personal` | 708 |
| 如何分派、汇报、交接和跟踪项目 | `coordination` | 1,918 |
| 何时适合多 Agent 协作 | `teams` | 4,935 |
| 记忆如何保存和召回 | `memory` | 899 |
| 什么时候该遗忘或更新 | `updates` | 522 |
| 工具调用怎样限制信息和权限 | `tools` | 1,941 |
| 如何控制上下文与预算 | `context` | 868 |

主题是按题名和摘要匹配短语得到的阅读线索。同一篇可以命中多组。8,737 条没有命中这些短语，仍保留在全部候选中。学科归属、同行评审、实验设计和结论可迁移性都需要继续查阅原文。

## 复核或更新目录

在仓库根目录使用 Python 3.10 或更新版本。已有本地缓存时，`report`、`catalog` 和 `search` 都不联网。命令行的 `--text` 同时检索标题和摘要，`--unread` 过滤掉已有 PDF 清单中的论文。

```bash
python3 scripts/agent_research.py report --through 2026-12-14
python3 scripts/agent_research.py search --through 2026-12-14 --topic personal --topic memory --unread
python3 scripts/agent_research.py search --through 2026-12-14 --topic coordination --text delegation
python3 scripts/agent_research.py catalog --through 2026-12-14 --output dist/kiana-desk-local/kiana-agent-papers-2026-12-14.html
python3 scripts/test_agent_research.py
```

新环境需要先联网运行一次采集命令。脚本只向公开检索接口请求题录，不提交项目文件、个人记忆或工作台数据。默认缓存位于本地 `reference_paper/agent-survey/pages/`，可用 `--cache` 指定单独目录。已经完整保存的分页会复用。不要并行发起多份采集，遵守 [arXiv API 使用条款](https://info.arxiv.org/help/api/tou.html)。如果需要全库的持续镜像，按 [arXiv 大批量数据说明](https://info.arxiv.org/help/bulk_data.html)使用专门的元数据协议。

```bash
python3 scripts/agent_research.py fetch --through 2026-12-14
```

### 复核四份会议选读

从 [ACL Anthology](https://aclanthology.org/) 查到的四份发表版在本地单列。可以用[文件清单](agent-publications.sha256)复核，无需模型或账号。题录、PDF 和生成的检索页均保存在本机，不随程序分发。

```bash
sha256sum --check docs/wiki/reference/agent-publications.sha256
```

### 重建会议和期刊目录

本机已保留压缩后的候选题录。第一条命令从题录导出离线页，并将统计写到标准输出。浏览器测试使用[本机验证](../12-validation.md#在本地复核)说明的 `KIANA_PLAYWRIGHT` 和 `KIANA_CHROME`，需先生成两页。

```bash
python3 scripts/agent_publications.py --output dist/kiana-desk-local/kiana-agent-publications-2026-12-01.html
python3 scripts/test_agent_publications.py
node --test scripts/test_agent_catalog.mjs
```

新环境先准备好上面的 arXiv 缓存，再下载指定的 DBLP 快照。原始压缩文件约 1.1 GB。脚本按流解析，无需展开成整份 XML，也不访问外部 DTD。只存档筛出的题名、会刊、来源、年份、比对结果和检索统计。arXiv 数据变动会改变同题名结果。

```bash
mkdir -p reference_paper/agent-survey
file=reference_paper/agent-survey/dblp-2026-12-01.xml.gz
curl -fL -C - https://drops.dagstuhl.de/storage/artifacts/dblp/xml/2026/dblp-2026-12-01.xml.gz -o "$file"
python3 scripts/agent_publications.py --xml "$file" --output dist/kiana-desk-local/kiana-agent-publications-2026-12-01.html
```
