# 实时图谱维护

`REPO-ATLAS.md`、`ARCHITECTURE-MAP.md`、模块索引与协议快照由源码生成，不应手改。普通查询只在内存中刷新，不会改写跟踪文件；显式同步才会原子更新生成物。

- 查看实时结构：`python -X utf8 scripts/maint-map.py graph --format json`
- 检查是否漂移：`python -X utf8 scripts/maint-map.py graph --format check`
- 同步生成物：`python -X utf8 scripts/maint-map.py graph --format sync`

检查只比较源码指纹和确定性渲染结果，不使用当前日期作为差异依据；本地缓存位于 `.cache/`，提交钩子只刷新缓存，不暂存文件。结构调整后先运行 `check`，有意变更再运行 `sync`，并把生成物与源码一起审阅。

## Agent 接手与交付

查询自动按源码内容刷新，按路径打破同等行数的排序平局，统一换行符。显式同步会写入本机缓存。需要提交后刷新缓存时可在本仓配置 `git config core.hooksPath .githooks`。不自动暂存、不替用户提交。不同源码副本分别生成文档，各自使用独立 Cargo 目标目录；避免时间戳复用到另一份源码的编译产物。快速套件在编译失败时显示前四条编译诊断，缺少预期测试程序也视为失败。
