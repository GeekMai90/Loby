# publishing/ - 导出与发布能力

> L2 | 父级：[../AGENTS.md](../AGENTS.md)

<directory>
components/ - 导出面板、条件发布入口、GitHub 目标实例、项目绑定与 Starlight 同步、墨问/微信界面与公众号主题工作室
hooks/ - 项目导出状态、应用级发布目标状态与浏览器副作用协调
model/ - 渠道/发布目标契约、GitHub 博客与帮助中心 payload、渲染器、主题注册/存储/会话、预览与 Tauri API 适配
</directory>

`model/wechatRenderer.ts` 的 createWechatPreviewParser 由公众号排版弹窗与主题工作室各自创建，仅复用最近一次图片地址替换后完全相同的 Markdown 解析任务。关闭弹窗或卸载窗口即释放，解析失败可重试。主题变换、清洗、样式内联与复制继续使用本次排版结果，草稿发布独立解析。

`model/summaryPreflight.ts` 统一在最终发布操作前为摘要为空的单篇或项目范围文稿调用 app 注入的摘要生成器；app 只在默认 Provider 已配置时注入它，没有可用 AI 时保留空摘要并继续发布；已有 `description` 原样复用，生成结果随正常文稿元信息回写。

`components/PublishingTargetDialog.tsx` 是项目发布绑定到具体对话框的分流 host：只解析 ready 的 target ID，按 Hugo 博客或 Starlight 文档站选择对应 lazy surface，并把项目写回、设置入口和摘要生成器作为 app 回调注入；不拥有发布结果或项目状态。

`components/DocumentPublishingDialogs.tsx` 是当前文稿发布 overlay 的组合边界：按 app 注入的公众号、WordPress/墨问和 GitHub 博客打开状态选择 lazy surface，统一传递当前项目、最新编辑器正文、摘要生成器与文稿元信息写回，不持有渠道状态机。

`components/ProjectPublishingSettingsHost.tsx` 是项目草稿中发布设置附加内容的按需加载边界；项目草稿、发布目标 registry 与写回回调由 App 注入，host 不拥有项目发布绑定或持久化。

公众号主题工作室助手复用 `features/assistant` 的通用 composer、附件模型、长文本粘贴阈值与临时/受管持久化链路；主题模块只负责主题上下文、结果协议和预览事实，不再维护图片专用输入或旧 `images` 会话字段。macOS 桌面端的公众号预览复制按钮先用原生命令写入文稿摘要与标题并跨过剪贴板管理器的监听周期，再让 WebKit 从临时 DOM 选区复制富文本排版；空摘要跳过，最终 HTML 清除明确隐藏的节点。非 macOS 环境与主题工作室复制按钮仍只写入排版 HTML。

`model/export.ts` 的统一 Markdown HTML renderer 与编辑器共同消费 `shared/lib/cjkStrongEmphasis.ts`：当 `**...**` 内文以中文标点结尾且关闭标记后紧接中文时，预览、公众号主题、富文本复制和草稿 HTML 都保留 `strong` 结构；两条公众号导出路径同时保护转义标记、行内代码与链接边界，并以逐行、非交叉 delimiter 配对兼容粗体内侧的半角、全角、不换行与零宽空白，禁止未闭合标记、同一行相邻粗体或相邻段落互相串联。源 Markdown 的格式化路径另行写入标准兼容空格，发布渲染只改副本并清理私有边界占位。

公众号主题统一通过 `model/wechatThemes.ts` 的类型化 registry 扩展。Markdown/HTML bundle 中的本地图片统一导出为标准 Markdown 可移植引用，兼容输入的 Obsidian embed 不作为输出方言。设置页先以“发布目标”目录管理 GitHub、墨问与微信公众号渠道接入，再在已接入 GitHub 下展示同构的具体目标目录；渠道行与子目标行只显示名称和更多菜单，不把身份动作、敏感字段或仓库表单平铺在列表中。微信公众号 AppID 存在 app-config，AppSecret 只进入 native secret store；设置页只读本地状态，显式验证或预览中的真实推送才访问微信。公众号预览保留复制/图床入口并新增草稿按钮，使用当前主题重新渲染，第一张本地图片作为封面，正文图片上传到微信 CDN；只新增或更新草稿，不执行正式发布，不修改源 Markdown。草稿 `media_id` 与 AppID 按稳定 target ID 写入 `publications`，仅在相同 AppID 下复用更新。GitHub 目标 registry 默认没有实例，只内置 `Hugo 博客` 与 `Starlight 文档站` 两种通用适配器，用户保存的私人站点均为普通实例；旧博客和帮助中心配置迁移出的实例继续保留。GitHub 目标参数以应用级 registry 持久化在 app-config，项目在 `project.toml` 中只保存一对一 target ID 引用和 Starlight 分组投影；分享入口只从当前项目绑定且可用的目标生成，收件箱、笔记或未绑定项目不得看到其他项目的 GitHub 目标。GitHub App Device Flow、令牌轮换、安装仓库缓存与发布时目标权限检查归 Rust；设置目录只读取本地凭证存在性来即时恢复“已添加”状态，进入页面不自动验证网络，只有用户显式刷新、打开仓库设置或真实发布才访问 GitHub。用户主动保存的 API Key 可由专用设置 command 回填到受控密码框，但不得进入 renderer 持久化、写作库、日志和审阅文本；GitHub OAuth token、refresh token 与设备授权秘密仍只停留在 Rust。文稿发布结果按 target ID 写入 `publications`，多个目标之间不得覆盖远端身份、URL 或 commit。

发布目标属于非首屏状态，只能在写作库恢复完成且真实路径确定后加载；`Loading library` 等启动占位值不得触发 native 读取或旧项目配置迁移。

公众号主题工作室只持有主题 manifest、revision、主题作用域会话（包括会话级临时模型选择）和主题结果协议；主题目录代表色由合并后的 `baseStyle.colors` 派生，AI patch 不直接拥有 `swatches`；AI 连接目录、Composer、会话上下文规划、stream 取消/引导、`assistant-ui` top-anchor 消息定位与通用图片/文档附件输入复用 `features/assistant` 的共享能力。主题助手仍以 `wechat-theme-designer` Skill 作为领域适配，不得把主助手的正文 proposal/action 状态机引入发布 feature，也不得为附件类型另起输入链路。

Hugo 与 Starlight 是同一 GitHub 发布管线的格式适配器：前者生成 page bundle 和博客 Front Matter，后者生成项目分组目录、Starlight Front Matter、图片路径与所有权清单。项目设置负责选择单一目标；只有 Starlight 绑定额外维护分组目录映射，新分组默认使用清理后的同名中文目录并立即保存映射，默认“待整理”永不自动启用。`HelpCenterSyncDialog` 只执行已绑定目标的单篇同步或项目增量发布，不再编辑仓库参数；`HugoBatchPublishDialog` 使用项目绑定的 Hugo 目标收集全部未归档文稿，完成所有 bundle 准备后通过一次 GitHub tree/commit 提交，失败时不产生部分提交。项目顶部“发布”与项目右键发布共用批量入口和完整发布范围，Starlight 继续沿用 `HelpCenterSyncDialog` 的项目同步流程。它通过 `HelpCenterSyncView` 复用墨问发布的确认、固定高度打字机进度、成功/错误恢复语法，单篇确认态提高文稿标题层级，并依次展示文稿规模、GitHub 仓库、实际发布目录与同步状态，不重复模态窗标题中的动态站点名称。单篇动作以发布输入指纹区分“同步”“更新”和禁用的“已同步”；旧记录回退比较编辑时间与上次发布时间，下一次成功同步后补齐指纹。成功后直接消费 native 返回的单篇 URL，并同时保留设置中站点地址作为网站出口。项目发布默认保留远端多余文稿，只有用户显式开启清理时，native 才按版本化所有权清单删除已不在当前发布范围内的文稿与配图；清理模式允许当前发布范围为空。`model/helpCenter.ts` 必须让单篇与项目发布生成同构 payload 并保持已发布 slug。

图床服务归“发布”设置页所有，不占用独立设置分类；发布主页在发布目标与 GitHub 子目标之后展示图床目录，进入具体阿里云 OSS 设置时由该二级页接管当前发布内容区。图床目录只显示 native 判定完整的配置，新建入口与腾讯云占位仍由 settings 编排，上传和 Secret 持久化继续归原生 publishing 领域。

Hugo `description` 与 WordPress `excerpt` 只来自当前文稿的 `description`；最终发布前摘要为空时先由统一预检补全，禁止使用项目描述或模板文案补位。未进入发布预检的纯转换函数仍原样保留空摘要，不自行生成或回退。

墨问与应用级 GitHub 目标发布共用无渠道图标的“发布到 + 目标名称”紧凑标题栏、`PublishDocumentSummary` 确认摘要、`PublishTypewriterLoader`、`direct-publish-body` 进度几何和成功态反馈。确认态的文稿标题使用统一分组标题层级，并统一显示字符数与 Markdown 图片引用数；可见范围只保留正常字号标签，右侧使用较正文更低视觉权重的紧凑等分选择器，不重复解释当前选择。确认态只展示文章信息与公开/私密选择，不发 GitHub 网络请求，也不暴露内部 slug；用户点击“发布”或“更新”后，进度状态首先检查 GitHub 连接与目标仓库权限，授权类错误进入“前往设置”，临时错误保留“重试”。公开/私密只改变发布 payload，主操作仅按历史发布状态命名为“发布”或“更新”。发布中和成功态不重复文章摘要，成功态通过 `CopyPublishLinkButton` 复制 native 返回的真实文章地址。`MowenPublishView` 与 `GitHubPublishView` 是不持有发布副作用的渠道状态视图，由业务 Dialog 和设计系统共同消费，渠道控制器只提供真实阶段到百分比/文案的映射。发布成功后父级会按 target ID 回写文稿元数据，Dialog 本地 success 状态不得因此重置为确认态。

微信公众号草稿从主题预览按钮进入独立紧凑确认模态窗，不在预览表面直接执行网络请求或显示悬浮结果。`WechatDraftPublishView` 与墨问/GitHub 使用同一 `ready → publishing → success/error` 语法、`PublishTypewriterLoader`、`Progress` 和 `direct-publish-body` 固定几何；确认态统一显示标题、字符数和 Markdown 图片引用数，并以无底色摘要行列出公众号草稿箱、当前主题与封面来源，不重复发布位置说明。主操作按相同 AppID 下的 `media_id` 显示“发布”或“更新”。进度只映射 native 已发出的连接、正文图片、封面、创建/更新与完成事件。AppID/AppSecret 配置错误进入“前往设置”，`40164` 白名单与临时网络错误必须保留“重试”。

[PROTOCOL]: 变更时更新此头部，然后检查 AGENTS.md
