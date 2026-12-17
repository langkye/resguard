# var/ —— 开发期运行产物

零配置直启（`cargo run -p resguard -- daemon`）把运行产物放在这里，全部不入版本控制：

- `var/run/`：socket 与单实例锁（daemon 自动创建末级，权限 0700）
- `var/data/`：历史库（`conf/resguard.toml` 的 `[store] path` 指向这里）
- `var/logs/`：开发期日志（`scripts/dev.sh` 的 tee 落点；产品本身不写文件日志）

正式部署不用这个目录：socket 在 systemd 给的运行时目录，库路径在配置里指到数据盘。
