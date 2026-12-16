import { expect, open, test } from "nsh/test";
import { appInfo } from "nsh";

const visualTest = appInfo().name === "Cursor-BYOK-Next UI Tests" ? test : test.skip;

for (const colorScheme of ["light", "dark"] as const) {
  visualTest(`${colorScheme} 更新说明弹窗`, async () => {
    const app = await open("./Visual.tsx", {
      width: 1100,
      height: 800,
      platform: "macos",
      locale: "zh-CN" as const,
      host: { params: { colorScheme, showUpdate: true } },
    });
    await app.waitUntil(() => app.texts().includes("更新到 v1.1.0"));
    expect(app.texts()).toContain("新功能");
    await app.screenshot(`/tmp/cursor-byok-next-${colorScheme}-update-dialog.png`);
  });

  visualTest(`${colorScheme} 更新下载进度`, async () => {
    const app = await open("./Visual.tsx", {
      width: 1100,
      height: 800,
      platform: "macos",
      locale: "zh-CN" as const,
      host: { params: { colorScheme, showUpdate: true, updateStatus: "downloading" } },
    });
    await app.waitUntil(() => app.texts().includes("正在下载更新…"));
    await app.screenshot(`/tmp/cursor-byok-next-${colorScheme}-update-downloading.png`);
  });
}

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
    await app.press("数据概览");
    expect(app.texts()).toContain("Token 用量");
    expect(app.texts()).toContain("LLM 调用");
    await app.screenshot(`/tmp/cursor-byok-next-${colorScheme}-overview.png`);
    await app.press("供应商");
    await app.press("安装本地 CA…");
    expect(app.texts()).toContain("安装本地 CA");
    await app.screenshot(`/tmp/cursor-byok-next-${colorScheme}-dialog.png`);
    await app.keyboard.press("Escape");
    expect(app.texts()).not.toContain("证书授权需要管理员密码。应用只复制命令，不会替你执行。");
    await app.press("调用详细");
    expect(app.texts()).toContain("GPT-5");
    await app.screenshot(`/tmp/cursor-byok-next-${colorScheme}-calls.png`);
    await app.press("查看 GPT-5 的详情");
    expect(app.texts()).toContain("Call ID");
    await app.screenshot(`/tmp/cursor-byok-next-${colorScheme}-call-details.png`);
    await app.press("返回");
    await app.press("供应商");
    await app.waitUntil(() => app.texts().includes("Local Magpie"));
    expect(app.texts()).toContain("127.0.0.1:3425 · 0 个模型 · 只读同步");
    await app.screenshot(`/tmp/cursor-byok-next-${colorScheme}-providers.png`);
    await app.press("id:provider-row-acme-openai");
    await app.waitUntil(() => app.texts().includes("1.0M"));
    expect(app.texts()).toContain("其他");
    await app.screenshot(`/tmp/cursor-byok-next-${colorScheme}-provider-detail.png`);
    await app.scroll("模型目录", 400);
    await app.screenshot(`/tmp/cursor-byok-next-${colorScheme}-provider-models.png`);
    // 详情是对话框，滚到底部也能直接点关闭。
    await app.press("id:provider-detail-close");
    await app.waitUntil(() => !app.texts().includes("删除供应商"));
    await app.press("id:provider-row-local-magpie");
    await app.waitUntil(() => app.texts().includes("本地网关地址"));
    await app.screenshot(`/tmp/cursor-byok-next-${colorScheme}-local-magpie-detail.png`);
    await app.press("id:provider-detail-close");
    await app.waitUntil(() => !app.texts().includes("本地网关地址"));
    // Escape 关闭添加弹窗这一步在本机渲染器上一直失败（早于页头改动），放在最后，
    // 免得它挡住前面的供应商详情断言。
    await app.press("id:providers-add-open");
    await app.waitUntil(() => app.texts().includes("自定义供应商"));
    await app.press("OpenAI Responses");
    await app.screenshot(`/tmp/cursor-byok-next-${colorScheme}-provider-add.png`);
    await app.keyboard.press("Escape");
    await app.waitUntil(() => !app.texts().includes("自定义供应商"));
    await app.press("系统设置");
    expect(app.texts()).toContain("/Users/test/.cursor-byok-next");
    await app.screenshot(`/tmp/cursor-byok-next-${colorScheme}-settings.png`);
    await app.press("id:settings-language");
    await app.waitUntil(() => app.texts().includes("English"));
    await app.screenshot(`/tmp/cursor-byok-next-${colorScheme}-settings-select-open.png`);
    await app.keyboard.press("Escape");
    await app.press("id:settings-tab-network");
    await app.waitUntil(() => app.shows("id:settings-backup-export"));
    await app.screenshot(`/tmp/cursor-byok-next-${colorScheme}-settings-backup.png`);
    await app.press("id:settings-backup-export");
    await app.waitUntil(() => app.shows("id:backup-export-encrypt"));
    await app.press("id:backup-export-encrypt");
    await app.waitUntil(() => app.shows("id:backup-export-password"));
    await app.screenshot(`/tmp/cursor-byok-next-${colorScheme}-backup-export-dialog.png`);
    await app.keyboard.press("Escape");
    await app.waitUntil(() => !app.shows("id:backup-export-confirm"));
    await app.press("id:settings-backup-import");
    await app.waitUntil(() => app.shows("id:backup-import-confirm"));
    await app.screenshot(`/tmp/cursor-byok-next-${colorScheme}-backup-import-dialog.png`);
    await app.keyboard.press("Escape");
    await app.waitUntil(() => !app.shows("id:backup-import-confirm"));
    await app.press("id:settings-tab-all");
    await app.scroll("本地端口", 400);
    await app.screenshot(`/tmp/cursor-byok-next-${colorScheme}-settings-appearance.png`);
    await app.window("main").pressClose();
    expect(app.window("main").state()?.visible).toBe(false);
    await app.host.send("tray.open", {});
    await app.waitUntil(() => app.window("main").state()?.visible === true);
    expect(app.window("main").state()?.focused).toBe(true);
  });
}
