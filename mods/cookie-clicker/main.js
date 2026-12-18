// Mod de Cookie Clicker (Steam). El joc és Electron: les galetes són al heap de V8 i es mouen,
// així que en comptes d'un trainer de memòria fem servir el sistema de mods oficial del joc.
Game.registerMod("trainer lab", {
	init: function () {
		let infinite = false;
		let floor = 0;

		// Galetes infinites: el saldo no pot baixar mai mentre està actiu
		Game.registerHook("logic", function () {
			if (infinite) floor = Game.cookies = Math.max(Game.cookies, floor);
		});

		window.addEventListener("keydown", function (e) {
			if (e.key === "F5") {
				Game.Earn(1000000);
				Game.Notify("+1 milió de galetes", "", [10, 0], 2);
			} else if (e.key === "F6") {
				infinite = !infinite;
				floor = Game.cookies;
				Game.Notify("Galetes infinites: " + (infinite ? "ON" : "OFF"), "", [10, 0], 2);
			} else if (e.key === "F7") {
				new Game.shimmer("golden");
			} else return;
			e.preventDefault();
		});

		Game.Notify("Trainer Lab carregat", "F5 +1M · F6 infinites · F7 galeta daurada", [10, 0], 6);
	},
});
