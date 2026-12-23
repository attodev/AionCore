// Written by AionCore (fork(opencode)); edits are overwritten.
// opencode needs the gateway key in its own environment. Shell commands do not.
export default {
  id: "aionui.shell-env",
  async setup(ctx) {
    await ctx.shell.hook("create.before", (event) => {
      delete event.env.AIONUI_NEWAPI_KEY
    })
  },
}
