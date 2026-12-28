extends Node
## Mod de Trainer Lab per a Click the Button: F5 suma monedes i F6 suma punts de renaixement.

const AMOUNTS := {
	KEY_F5: ["Gold Coin", 1e17],
	KEY_F6: ["Rewind Coin", 1000.0],
}


func _ready() -> void:
	process_mode = Node.PROCESS_MODE_ALWAYS


func _input(event: InputEvent) -> void:
	var key := event as InputEventKey
	if key == null or not key.pressed or key.echo or not AMOUNTS.has(key.keycode):
		return
	var save := get_node_or_null("/root/SaveGame")
	if save == null or not "cashes_resources" in save:
		return
	for coin: Variant in save.cashes_resources:
		if coin != null and coin._name == AMOUNTS[key.keycode][0]:
			# La funció del joc: suma, actualitza el marcador i avisa la resta de pantalles.
			coin.add_value(AMOUNTS[key.keycode][1])
