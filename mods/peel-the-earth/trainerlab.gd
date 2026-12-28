extends Node
## Mod de Trainer Lab per a Peel the Earth: F5 suma 10 milions de diners.
## Els noms del joc estan ofuscats i poden canviar a cada versió; només es fan servir els que no ho estan.

const AMOUNT := 10_000_000


func _ready() -> void:
	process_mode = Node.PROCESS_MODE_ALWAYS


func _input(event: InputEvent) -> void:
	var key := event as InputEventKey
	if key != null and key.pressed and not key.echo and key.keycode == KEY_F5:
		_add_money()


func _add_money() -> void:
	var scene := get_tree().current_scene
	var state: Variant = scene.get("state") if scene != null else null
	if not state is Object or not "money_cm2" in state or not "crew" in state:
		return
	# Amb amics connectats els diners són de tots: el mod només funciona jugant sol.
	if state.crew.filter(func(member: Variant) -> bool: return member.here).size() > 1:
		return
	state.money_cm2 += AMOUNT
	# El senyal que refresca el marcador té el nom ofuscat, però no el del seu argument.
	for sig: Dictionary in state.get_signal_list():
		if sig.args.size() == 1 and sig.args[0].name == "money_cm2":
			state.emit_signal(sig.name, state.money_cm2)
