# 决策记录

- 已完成：batch 1 记录写入 state/migrated.json。
- 已否决：全量重写 migrated.json；原因：会丢掉已有批次，重复执行也不安全。
- 采用：读取已有记录后追加新记录，按 id 去重。
