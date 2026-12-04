# 主题

自定义主题放在 `%APPDATA%\winc\themes\`，文件名任意，主题名取 JSON 里的 `name`。
Winc 会在运行时监视这个目录，改完保存即可生效，不用重启。

## GoLand Dark

`goland-dark.json` 是 GoLand（Islands Dark / Darcula 系）的编辑器配色，并额外用
`syntax.namespace`、`syntax.functionDeclaration` 和 `syntax.typeReference` 区分 Go 的
包名、函数声明与用户类型引用：

| 键 | 颜色 | 用在哪 |
| --- | --- | --- |
| `functionDeclaration` | `#56A8F5` | `func Name(` 的声明 |
| `function` | `#B09D79` | 函数、方法调用 |
| `typeReference` | `#6FAFBD` | 用户类型引用（`var x Name`、`Name{}`） |
| `type` | `#CC7832` | 内置类型、内置函数和内置常量 |
| `property` | `#C77DBB` | 常量 |
| `namespace` | `#AFBF7E` | 包名 |
| `text` | `#BCBEC4` | 变量、参数、字段、类型声明 |

```powershell
Copy-Item themes\goland-dark.json "$env:APPDATA\winc\themes\goland-dark.json"
```

然后在 设置 → 外观 → 主题 里选 **GoLand Dark**。

包名着色依赖 gopls 的语义标记：只有 `lsp.enabled` 打开且当前文件的 Go 语言服务器是
gopls 时，`pkg.Name` 里的 `pkg` 才会取 `syntax.namespace`。没写这个键的主题会退回函数
名颜色，所以其他内置主题不受影响。
