import { expect, open, test } from "nsh/test";
import { appInfo } from "nsh";

const visualTest = appInfo().name === "Cursor-BYOK-Next UI Tests" ? test : test.skip;

for (const colorScheme of ["light", "dark"] as const) {
  visualTest(`${colorScheme} 主题下均可渲染，弹窗可用 Escape 关闭`, async () => {
    const app = await open("./Visual.tsx", {
      width: 1100,
      height: 720,
      platform: "macos",
      locale: "zh-CN" as const,
      host: { params: { colorScheme } },
    });
    await app.screenshot(`/tmp/cursor-byok-next-${colorScheme}.png`);
    await app.press("安装本地 CA…");
    expect(app.texts()).toContain("安装本地 CA");
    await app.screenshot(`/tmp/cursor-byok-next-${colorScheme}-dialog.png`);
    await app.keyboard.press("Escape");
    expect(app.texts()).not.toContain("证书授权需要管理员密码。应用只复制命令，不会替你执行。");
    await app.press("插件配置");
    await app.screenshot(`/tmp/cursor-byok-next-${colorScheme}-plugins.png`);
    await app.press("安装插件");
    await app.type("id:plugins-install-path", "/Users/test/Downloads/notes.byokplugin");
    await app.screenshot(`/tmp/cursor-byok-next-${colorScheme}-plugin-install.png`);
    await app.press("查看安装信息…");
    await app.screenshot(`/tmp/cursor-byok-next-${colorScheme}-plugin-install-preview.png`);
    await app.keyboard.press("Escape");
    await app.waitUntil(() => !app.texts().includes("确认安装此插件？"));
    await app.press("管理网关…");
    await app.waitUntil(() => app.texts().includes("添加上游网关"));
    expect(app.texts()).toContain("已连接网关");
    expect(app.texts()).toContain("http://127.0.0.1:3425");
    await app.screenshot(`/tmp/cursor-byok-next-${colorScheme}-plugin-gateways.png`);
    await app.scroll("模型目录", 300);
    await app.waitUntil(() => app.texts().includes("GPT-12 Astra · aihub-openai"));
    expect(app.texts()).toContain("目录刷新失败：网关返回 HTTP 502，仍在使用上次的目录。");
    await app.screenshot(`/tmp/cursor-byok-next-${colorScheme}-plugin-gateways-scrolled.png`);
    await app.scroll("模型目录", -900);
    await app.press("移除 >> nth=0");
    await app.waitUntil(() => app.texts().includes("移除这个网关？模型调用会立即停止。"));
    await app.screenshot(`/tmp/cursor-byok-next-${colorScheme}-plugin-remove-confirm.png`);
    await app.press("取消");
    await app.waitUntil(() => !app.texts().includes("移除这个网关？模型调用会立即停止。"));
    await app.screenshot(`/tmp/cursor-byok-next-${colorScheme}-plugin-remove-cancelled.png`);
    await app.press("返回");
    expect(app.texts()).toContain("1 个账号 · 13 个模型");
    await app.press("调用详细");
    expect(app.texts()).toContain("GPT-5");
    await app.screenshot(`/tmp/cursor-byok-next-${colorScheme}-calls.png`);
    await app.press("查看 GPT-5 的详情");
    expect(app.texts()).toContain("Call ID");
    await app.screenshot(`/tmp/cursor-byok-next-${colorScheme}-call-details.png`);
    await app.press("返回");
    await app.press("供应商");
    await app.press("id:providers-add-open");
    await app.waitUntil(() => app.texts().includes("自定义供应商"));
    await app.press("OpenAI Responses");
    await app.screenshot(`/tmp/cursor-byok-next-${colorScheme}-provider-add.png`);
    await app.keyboard.press("Escape");
    await app.waitUntil(() => !app.texts().includes("自定义供应商"));
    await app.press("id:provider-row-aihub-openai");
    await app.waitUntil(() => app.texts().includes("1.0M"));
    expect(app.texts()).toContain("Anthropic");
    expect(app.texts()).toContain("OpenAI");
    await app.screenshot(`/tmp/cursor-byok-next-${colorScheme}-provider-detail.png`);
    await app.scroll("模型目录", 400);
    await app.screenshot(`/tmp/cursor-byok-next-${colorScheme}-provider-models.png`);
    await app.scroll("模型目录", -400);
    await app.press("id:provider-detail-back");
    await app.press("系统设置");
    expect(app.texts()).toContain("/Users/test/.cursor-byok-next");
    await app.screenshot(`/tmp/cursor-byok-next-${colorScheme}-settings.png`);
    await app.scroll("本地端口", 400);
    await app.screenshot(`/tmp/cursor-byok-next-${colorScheme}-settings-appearance.png`);
    await app.window("main").pressClose();
    expect(app.window("main").state()?.visible).toBe(false);
    await app.host.send("tray.open", {});
    await app.waitUntil(() => app.window("main").state()?.visible === true);
    expect(app.window("main").state()?.focused).toBe(true);
  });
}
