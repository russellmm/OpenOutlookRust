import init, { mount_calendar, mount_people } from "./oo_ui_wasm.js";
init().then(() => {
  mount_calendar();
  mount_people();
});
