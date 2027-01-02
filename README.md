<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/logo/ferrite-lockup-dark.svg">
    <img alt="Orjux Ferrite" src="assets/logo/ferrite-lockup-light.svg" width="420">
  </picture>
</p>

<p align="center"><b>适用于 Radtel RT-950 Pro 的免费开源固件</b> · ORJUX 0.9.19 分支</p>
<p align="center">
  <a href="http://117.50.56.213/git/ORJUX/ferrite-Orjux">前往ORJUX社区下载发行版</a> ·
  <a href="http://117.50.56.213/git/ORJUX/ferrite-Orjux">ORJUX社区源码仓库</a> 
</p>

> 固件已在 ORJUX 社区成员自用的手台上长期运行。更新前请先完整备份手台数据，并保留备份文件。

## 快速上手

1. 打开[发行版页面](http://117.50.56.213/git/ORJUX/ferrite-Orjux)，下载最新版全端压缩包。
2. 解压后运行写频器 **Orjux Console**（压缩包内提供 Windows x64/x86、macOS、Android 版本）。
3. 用写频线连接手台，进入「安装」页面，先完成整机备份并保存备份文件。
4. 选择固件包安装：简体中文/英文用户使用 `OrjuxFerrite-0.9.19-betaXX.orj`，繁体中文用户使用 `OrjuxFerrite-0.9.19-繁中-betaXX.orj`。
5. 安装完成后按屏幕提示完成首次设置。需要恢复原厂固件时，在写频器的「恢复原厂」页面用之前的备份还原即可。

## 主要功能

- **三时隙收发**：A、B、C 三个时隙可同时接收 2～3 路信号，每个时隙独立设置频率或信道。
- **发射功能**：支持已验证频段发射、中继频差、CTCSS/DCS 亚音、跨段中继和发射超时提醒。
- **信道与扫描**：信道、区域管理，扫描和频谱显示。
- **APRS**：信标、带确认的消息、收到台站列表、数字中继、FX.25，以及蓝牙或有线 KISS。
- **FT8 / FT4**：支持 FT8/FT4 接收解码与 FT4 发射（当前为预览版；受 SI4732 硬件限制，低于 18 MHz 仅接收不能发射）。
- **多模式接收**：任意时隙收听 FM 广播、HF 接收（AM/SSB/CW）、美国/加拿大天气预警、GPS。
- **中文界面**：提供简体中文/英文与繁体中文固件，界面和菜单均为中文。
- **九宫格彩色直观菜单**：彩色双色图标一级菜单，一屏直达常用功能；图标数据存放于外置 SPI Flash。
- **低功耗**：空闲时处理器自动降频，待机电流约 19 mA（原厂约 64 mA）。

## 发行版说明

每个版本提供一个全端压缩包，包含：

- 简体中文/英文与繁体中文 `.orj` 固件（内附配套 SPI 部件，例如菜单图标 `hub-icons.bin`）
- Windows x64/x86、macOS、Android 写频器
- 群二维码、orjuxboot 与 `SHA256SUMS.txt`

固件使用 ORJUX 发布密钥签名，写频器会在安装前校验签名。校验文件可执行：

```sh
sha256sum -c SHA256SUMS.txt
```

## F437 扩容版

除了本仓库开源的 F403A 版本，ORJUX 还提供 **F437 扩容版**固件，面向将主控替换为 **AT32F437VMT7**（LQFP100，pin-to-pin 兼容原 AT32F403A）的 RT-950 Pro / 宾特 BT9000。F437 版拥有更大的片内 Flash（应用分区约 1.74 MB），界面与功能随主线同步更新。该版本不开源，不单独设立仓库，随全端压缩包一并发布。位于压缩包内 `orjuxboot/固件/` 文件夹，写频器需在顶部切换为 4+16。

当前全端预览包内为 `OrjuxFerrite-0.9.19-beta53-orjuxboot4.orjBT`：完整保留 `esftx 0.1.2`、FT8/FT4 接收、FT4 发射、监测解码、VT100 终端、卫星过境预测、SSTV、ACARS、POCSAG 等功能，不删减功能；刷新缓冲、字形缓存与屏幕缓存均按 F437 硬件放大。`.orjBT` 现随包携带 8 个外挂 SPI 部件（文本包、字库、国标字库、拼音、菜单图标、开机画面、终端模板、英文词典）；写频器「4+16 MB · OrjuxBoot 刷写」页底部有「刷入 SPI（字库、文本包、图标等）」选项（默认勾选），刷完 SLOT_A 并重启进应用后自动写入外挂 Flash，首次安装不再缺字库。固件同时保留对旧 build 外置 SPI 部件的兼容（按 magic/格式/长度/CRC 校验，不内嵌字库、不白屏）。旧版 `.orjBT` 不含 SPI 部件时该选项禁用并提示换用新包。

> **注意：F437 扩容版与 F403A 原版固件不能混刷。** 没有更换主控的机器请使用 F403A 固件包。

## 电量校准

电池百分比按出厂校准阈值分段插值，发射时冻结读数、松开 PTT 后保持 10 秒再采样，每 2 秒更新一次，每次最多变化 1 个点；持续上升 60 秒才判定为充电中。

满电点有两种设定方式：

- **自动学习**：充电电压达到 **8.15 V** 起进入学习状态，拔掉充电器后电池静置稳定约 5 分钟，自动把当时的电压记为 100%。充电器没拔（停在 CV 平台）时不会学习，避免把浮充电压当成满电点。
- **手动设定**：电池电压在 **7.90 V** 以上时，在电池校准页按 **OK** 把当前电压直接设为满电点；按 **#** 清除学习值、恢复出厂曲线（出厂曲线按 8.10 V 满电）。

进入方式：状态页 **电池** 行按 **OK**，或 `MENU 0 7 1 5`（显示 → 主题 → 电池校准）。

> beta19 / beta51 调整：自动学习起学电压由 8.30 V 降到 8.15 V、拔电判定由两档（96 mV）放宽到一档（48 mV），适配只能充到约 8.2 V 的 2S 电池组；手动设定门槛由 7.40 V 提高到 7.90 V，避免半电误按把整条曲线压低。

> beta20 / beta52 修复：解码与警报列表的路径映射错位——CW 解码、FT8、BB 机实验、寻狐测向原先整体串到下一行（点 FT8 进 BB 机实验、点 BB 机实验进寻狐测向）；现在第 6/7/8/9 行分别打开各自的设置或页面，数字键与 OK 行为一致。F437 同时保留旧 build 外置 SPI 部件兼容（不内嵌字库）。

> beta22 / beta54 修复：一、寻狐测向页底部频谱读数与秒数上移，不再与底部按键提示重叠截断；二、MDC 发送与解码恢复：DSP 任务按命令唤醒采集、尾音结束不再误停 MDC 采集，发送前清除残留完成标志并切到完整数据链滤波与增益再播 213ms 突发；三、APRS「本台」第 6/7/8 项（频率、频差、亚音）写入 APRS 记录持久化，关机重启后保留，旧记录无此段时读为「无」，非法值校验后归零。
>
> beta21 / beta53 修复：编辑已有信道时，用拼音选汉字后按 OK 字不进入输入框。原因是原厂/旧记录常把 16 字节信道名用空格填满，进入编辑时整段带入输入缓冲，再输入任何汉字都因超长被静默丢弃；现在编辑已有信道名/区域名/预设名/联系人名/DTMF 名时去掉末尾空格补齐，F403A 与 F437 同步修复。

## OrjuxBootloader

如果需要 **OrjuxBootloader**或者需要技术支持，欢迎扫描下方二维码加群联系我们：

<p align="center">
  <img src="assets/qr/orjux-wechat-group.png" alt="Orjux Ferrite 固件交流群微信二维码" width="260">
  <img src="assets/qr/orjux-qq-group.png" alt="Orjux 创作与开发交流群 QQ 二维码" width="260">
</p>

<p align="center">微信群（左） · QQ 群（右）</p>

## 安全须知

- 上电时发射功能会被首先锁定，发生异常时自动回到安全状态。
- 不会写入原厂校准数据（SPI `0x00F000–0x00FFFF`）和 Bootloader 更新区（`0x300000` 以上）。
- 频段、功率、发射超时和电池保护等发射限制由固件本身检查。
- **刷机前务必先备份整机数据，并确认备份文件能够正常打开。**

## 开发

固件使用 Rust 编写，基于 [Embassy](https://embassy.dev)，运行于 AT32F403A。

- 首次准备：`just setup`
- 查看命令：`just --list`
- 运行测试：`cargo test`
- 启动图形模拟器：`cargo simw`
- 生成全部界面预览图：`cargo sim`
- 构建可刷写固件（无 vt100 的 tx 版本）：`VER=0.9.19-betaXX sh tools/mkbtf.sh tx no-vt100`

代码结构、构建、测试与刷写说明见 [DEVELOPING.md](DEVELOPING.md)。

## 反馈与贡献

欢迎在 [ORJUX Git 仓库](http://117.50.56.213/git/ORJUX/ferrite-Orjux) 提交 Issue 反馈 Bug、功能建议或改进方案。提交代码前请先阅读 [CONTRIBUTING.md](CONTRIBUTING.md)。

## 许可证与致谢

- 本项目基于上游 [Ferrite](https://github.com/FerriteFW/ferrite)，遵循 [PolyForm Noncommercial 1.0.0](LICENSE.md) 许可证：允许任何非商业用途；销售固件、随手台预装销售或提供基于本固件的商业服务需要获得商业授权。上游版权归 Alex Harvey 所有。
- ORJUX 分支的修改与维护由 ORJUX 社区完成。
- 固件包含其他开源项目（Rust crates、字体等），其许可证见 [THIRD-PARTY-LICENSES.md](THIRD-PARTY-LICENSES.md)。
- “Ferrite”“Ferrite Console”“Ferrite Pocket”及原版 Logo 用于 FerriteFW 官方发行版；修改后的构建请使用其他名称，详见 [TRADEMARKS.md](TRADEMARKS.md)。
