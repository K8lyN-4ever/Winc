# 主题

自定义主题放在 `%APPDATA%\winc\themes\`，文件名任意，主题名取 JSON 里的 `name`。
Winc 会在运行时监视这个目录，改完保存即可生效，不用重启。

## GoLand Dark

`goland-dark.json` 是 GoLand（Islands Dark / Darcula 系）的编辑器配色，并额外用
`syntax.namespace` 给 Go 的包名上了 GoLand 的黄色 `#98A650`。

```powershell
Copy-Item themes\goland-dark.json "$env:APPDATA\winc\themes\goland-dark.json"
```

然后在 设置 → 外观 → 主题 里选 **GoLand Dark**。

包名着色依赖 gopls 的语义标记：只有 `lsp.enabled` 打开且当前文件的 Go 语言服务器是
gopls 时，`pkg.Name` 里的 `pkg` 才会取 `syntax.namespace`。没写这个键的主题会退回函数
名颜色，所以其他内置主题不受影响。
