#include "main.h"
#include "util.h"

// --- 外部変数の実体定義 ---
EDIT_HANDLE* edit_handle;
LOG_HANDLE* logger;
CONFIG_HANDLE* config;

static std::wstring Plugin_Name;
static std::wstring Plugin_Title;
static std::wstring Plugin_Info;

static std::vector<std::wstring> g_registered_menu_names;

/// 回転中心@Basic_S スクリプトが導入されているか
static bool g_has_basic_s = false;

// forward declarations for callbacks used by dispatcher
static void __cdecl split_basic_effect_callback(EDIT_SECTION* edit);

// enum_effect_name のコールバック: エフェクト名を UTF-8 に変換して対応するリストへ追加する
static void __cdecl collect_effect_name(void* /*param*/, LPCWSTR name, int type, int /*flag*/) {
	if (!name) return;
	int sz = WideCharToMultiByte(CP_UTF8, 0, name, -1, nullptr, 0, nullptr, nullptr);
	if (sz <= 0) return;
	std::vector<char> buf(sz);
	WideCharToMultiByte(CP_UTF8, 0, name, -1, buf.data(), sz, nullptr, nullptr);
	std::string s(buf.data());

	if (type == EDIT_HANDLE::EFFECT_TYPE_OUTPUT) {
		OUTPUT_SECTION_LIST.push_back(s);
	}
	else if (type == EDIT_HANDLE::EFFECT_TYPE_CONTROL) {
		NON_OUTPUT_SECTION_OBJECT_LIST.push_back(s);
	}
}

struct ItemCallData {
    int group; // ItemGroup
	int action; // ItemActionCode
	OBJECT_HANDLE object;
	LPCWSTR effect;
};

/// 選択オブジェクトまたはフォーカスオブジェクトを取得する
static OBJECT_HANDLE get_target_object(EDIT_SECTION* edit, int index) {
	OBJECT_HANDLE obj = edit->get_selected_object(index);
	if (!obj) {
		obj = edit->get_focus_object();
		if (!obj) {
			logger->info(logger, config->translate(config, L"選択オブジェクトがありません。"));
			MessageBeep(-1);
		}
	}
	return obj;
}

/// 上レイヤーにある重複オブジェクトを探す
static OBJECT_HANDLE find_object_above(
	EDIT_SECTION* edit,
	const OBJECT_LAYER_FRAME& lf,
	OBJECT_LAYER_FRAME& out_lf)
{
	for (int j = 1; j < SAFE_LAYER_LIMIT; j++) {
		if (lf.layer - j < 0) break;
		OBJECT_HANDLE obj = edit->find_object(lf.layer - j, lf.start);
		if (!obj) continue;
		out_lf = edit->get_object_layer_frame(obj);
		if (lf.end >= out_lf.start) return obj;
	}
	logger->info(logger, config->translate(config, L"上のオブジェクトが存在しません。"));
	MessageBeep(-1);
	return nullptr;
}

/// 結合失敗時に元オブジェクトの復旧を試みる
/// @return 復旧に成功した場合は true
static bool try_recover_objects(
	EDIT_SECTION* edit,
	const std::string& source_alias,
	const OBJECT_LAYER_FRAME& source_lf,
	const std::string& selected_alias,
	const OBJECT_LAYER_FRAME& selected_lf,
	const std::string& merged_alias_str)
{
	MessageBeep(-1);
	auto chk1 = edit->create_object_from_alias(
		source_alias.c_str(),
		source_lf.layer,
		source_lf.start,
		source_lf.end - source_lf.start
	);
	auto chk2 = edit->create_object_from_alias(
		selected_alias.c_str(),
		selected_lf.layer,
		selected_lf.start,
		selected_lf.end - selected_lf.start
	);

	if (chk1 && chk2) {
		edit->set_focus_object(chk2);
		logger->warn(logger, config->translate(config, L"フィルタ結合に失敗しました。元オブジェクトを復旧しました。"));
	}
	else {
		logger->warn(logger, config->translate(config, L"元オブジェクトの作成に失敗しました。"));
	}
	std::wstring merged_alias_w = utf8_to_wide(merged_alias_str);
	logger->verbose(logger, merged_alias_w.c_str());
	return (chk1 && chk2);
}

/// フィルタ分離
/// 選択中オブジェクトのフィルタ効果部をフィルタオブジェクトに分離する
static void do_split_filters(EDIT_SECTION* edit, OBJECT_HANDLE obj, LPCWSTR effect, int action) {
	auto lf = edit->get_object_layer_frame(obj);
	const char* alias_c = edit->get_object_alias(obj);
	std::string alias = alias_c ? alias_c : std::string();

	std::string new_src_alias;
	std::string target_alias;
	if (!split_alias_by_action(alias, effect, action, new_src_alias, target_alias)) {
		logger->info(logger, config->translate(config, L"抽出できるフィルタ効果がありません。"));
		MessageBeep(-1);
		return;
	}

	// === 元オブジェクトの置き換え ===
	edit->delete_object(obj);
	{
		auto new_obj0 = edit->create_object_from_alias(
			new_src_alias.c_str(),
			lf.layer,
			lf.start,
			lf.end - lf.start
		);
		if (!new_obj0) {
			logger->warn(logger, config->translate(config, L"元オブジェクトの作成に失敗しました。"));
			return;
		}
	}

	// === 複製先フィルタの追加 ===
	bool created = false;
	int free_layer = find_available_layer(edit, lf.layer + 1, lf.start, lf.end);
	if (free_layer != -1) {
		auto new_obj = edit->create_object_from_alias(
			target_alias.c_str(),
			free_layer,
			lf.start,
			lf.end - lf.start
		);
		if (new_obj) {
			edit->set_object_name(new_obj, nullptr);
			edit->set_focus_object(new_obj);
			created = true;
		}
	}

	if (!created) {
		logger->warn(logger, config->translate(config, L"フィルタ効果オブジェクトの作成に失敗しました。"));
	}
}


/// フィルタ分離（グループ制御）
/// 選択中オブジェクトのフィルタ効果部をグループ制御オブジェクトに分離する
static void __cdecl do_split_filters_for_group(EDIT_SECTION* edit, OBJECT_HANDLE obj, LPCWSTR effect, int action) {
	auto lf = edit->get_object_layer_frame(obj);
	const char* alias_c = edit->get_object_alias(obj);
	std::string alias = alias_c ? alias_c : std::string();

	std::string new_src_alias;
	std::string target_alias;
	if (!split_alias_by_action(alias, effect, action, new_src_alias, target_alias)) {
		logger->info(logger, config->translate(config, L"抽出できるフィルタ効果がありません。"));
		MessageBeep(-1);
		return;
	}
	logger->verbose(logger, utf8_to_wide(new_src_alias).c_str());
	logger->verbose(logger, utf8_to_wide(target_alias).c_str());

	// === 元オブジェクトの置き換え ===
	edit->delete_object(obj);
	{
		bool created = false;
		int free_layer = find_available_layer(edit, lf.layer + 1, lf.start, lf.end);
		if (free_layer != -1) {
			auto new_obj0 = edit->create_object_from_alias(
				new_src_alias.c_str(),
				free_layer,
				lf.start,
				lf.end - lf.start
			);
			if (new_obj0) {
				created = true;
			}
		}
		if (!created) {
			logger->warn(logger, config->translate(config, L"元オブジェクトの作成に失敗しました。"));
			return;
		}
	}

	// 選択レイヤーにグループ制御を追加
    auto group_obj = try_create_group(
        edit,
        target_alias,
        lf.layer, lf.start,
        lf.end - lf.start
    );

    if (!group_obj) {
        logger->warn(logger, config->translate(config, L"グループ制御オブジェクトの作成に失敗しました。"));
        return;
    }

	edit->set_object_name(group_obj, nullptr);
	edit->set_focus_object(group_obj);
}


/// オブジェクトメニュー「フィルタ分離（画像合成）」
/// 選択中オブジェクトのフィルタ効果部を画像合成オブジェクトに分離する
static void __cdecl do_split_filters_for_composite(EDIT_SECTION* edit, OBJECT_HANDLE obj, LPCWSTR effect, int action) {
	auto lf = edit->get_object_layer_frame(obj);
	const char* alias_c = edit->get_object_alias(obj);
	std::string alias = alias_c ? alias_c : std::string();

	std::string new_src_alias;
	std::string target_alias;
	if (!split_alias_by_action(alias, effect, action, new_src_alias, target_alias)) {
		logger->info(logger, config->translate(config, L"抽出できるフィルタ効果がありません。"));
		MessageBeep(-1);
		return;
	}
	logger->verbose(logger, utf8_to_wide(new_src_alias).c_str());
	logger->verbose(logger, utf8_to_wide(target_alias).c_str());

	// === 元オブジェクトの置き換え ===
	edit->delete_object(obj);
	{
		bool created = false;
		int free_layer = find_available_layer(edit, lf.layer + 1, lf.start, lf.end);
		if (free_layer != -1) {
			auto new_obj0 = edit->create_object_from_alias(
				new_src_alias.c_str(),
				free_layer,
				lf.start,
				lf.end - lf.start
			);
			if (new_obj0) {
				created = true;
			}
		}
		if (!created) {
			logger->warn(logger, config->translate(config, L"元オブジェクトの作成に失敗しました。"));
			return;
		}
	}

	// 選択レイヤーに画像合成を追加
	auto group_obj = try_create_composite(
		edit,
		target_alias,
		lf.layer, lf.start,
		lf.end - lf.start
	);

	if (!group_obj) {
		logger->warn(logger, config->translate(config, L"画像合成オブジェクトの作成に失敗しました。"));
		return;
	}

	edit->set_object_name(group_obj, nullptr);
	edit->set_focus_object(group_obj);
}


/// オブジェクトメニュー「基本効果分離」
/// 選択中オブジェクトの座標・中心座標・回転・拡大率・縦横比・透明度を基本効果フィルタに分離する
/// ※デフォルト値の場合は分離しない
static void __cdecl split_basic_effect_callback(EDIT_SECTION* edit) {
	int sel_num = edit->get_selected_object_num();
	int i = 0;
	do {
		OBJECT_HANDLE obj = get_target_object(edit, i++);
		if (!obj) return;

		auto lf = edit->get_object_layer_frame(obj);
		auto alias = edit->get_object_alias(obj);

		// === 解析開始 ===
		std::string a(alias);
		auto objs = parse_objects(a);

		// テーブル定義に基づいて基本効果フィルタを生成
		auto filters = build_basic_effect_filters(objs);

		// Basic_S未導入の場合は、回転中心@Basic_Sを除外する
		if (!g_has_basic_s) {
			filters.erase(
				std::remove_if(filters.begin(), filters.end(), [](const ObjSec& obj) {
					return obj.effect_name == u8"回転中心@Basic_S";
					}),
				filters.end()
			);
		}

		if (filters.empty()) {
			logger->info(logger, config->translate(config, L"分離する基本効果がありません。"));
			MessageBeep(-1);
			continue;
		}

		// フィルタを分離した後の元オブジェクトのパラメータをリセット
		reset_basic_effect_params(objs, filters);

		// フィルタを標準描画の直下に挿入
		int insert_idx = calc_start_index(objs);
		std::vector<ObjSec> new_objs = objs;
		for (auto& f : filters) {
			new_objs.insert(new_objs.begin() + insert_idx, f);
			insert_idx++;
		}

		std::string new_alias = extract_object_header(a) + rebuild_alias(new_objs, 0, 0);
		edit->delete_object(obj);
		auto new_obj = edit->create_object_from_alias(
			new_alias.c_str(),
			lf.layer,
			lf.start,
			lf.end - lf.start
		);
		if (!new_obj) {
			logger->warn(logger, config->translate(config, L"基本効果フィルタの作成に失敗しました。"));
			continue;
		}
		edit->set_focus_object(new_obj);
	} while (i < sel_num);
}
/// オブジェクト編集：設定項目メニューのオーバーロード
static void __cdecl split_basic_effect_callback(EDIT_SECTION* edit, OBJECT_HANDLE /*object*/, LPCWSTR /*effect*/, LPCWSTR /*item*/) {
	split_basic_effect_callback(edit);
}


/// オブジェクトメニュー「フィルタ結合」
/// 選択中オブジェクトを上レイヤーのオブジェクトに結合する
// Merge filters from a specific object into the object above.
// Signature matches split variants: takes target object, optional effect name and action code.
/// オブジェクトメニュー「フィルタ結合」
/// 指定オブジェクトの分離されたフィルタ群を上レイヤーのオブジェクトに結合する
static void __cdecl do_merge_filters(EDIT_SECTION* edit, OBJECT_HANDLE obj, LPCWSTR effect, int action) {
	if (!obj) return;

	auto selected_lf = edit->get_object_layer_frame(obj);
	const char* selected_alias_c = edit->get_object_alias(obj);
	std::string selected_alias = selected_alias_c ? selected_alias_c : std::string();
	auto selected_objs = parse_objects(selected_alias);

	// ログ: 選択オブジェクトのエイリアス
	if (logger) {
		logger->verbose(logger, utf8_to_wide(std::string("[merge] selected_alias:") + selected_alias).c_str());
		logger->verbose(logger, utf8_to_wide(selected_alias).c_str());
	}

	// 追加フィルタ効果がない場合
	auto filter_start_idx = calc_start_index(selected_objs, true);
	if (filter_start_idx >= selected_objs.size()) {
		logger->info(logger, config->translate(config, L"抽出できるフィルタ効果がありません。"));
		MessageBeep(-1);
		return;
	}

    // 分離対象を決定（util.cpp の split_alias_by_action を利用してエイリアス単位で分離）
	std::string new_selected_alias_str;
	std::string moved_alias_str;
  if (!split_alias_by_action(selected_alias, effect, action, new_selected_alias_str, moved_alias_str)) {
		logger->info(logger, config->translate(config, L"抽出できるフィルタ効果がありません。"));
		MessageBeep(-1);
		return;
	}

	// ログ: 分離結果
	if (logger) {
		logger->verbose(logger, utf8_to_wide(std::string("[merge] new_selected_alias_str:")).c_str());
		logger->verbose(logger, utf8_to_wide(new_selected_alias_str).c_str());
		logger->verbose(logger, utf8_to_wide(std::string("[merge] moved_alias_str:")).c_str());
		logger->verbose(logger, utf8_to_wide(moved_alias_str).c_str());
	}

	// 分離されたフィルタ群をパースして結合元オブジェクトに追加
	auto moved_filters = parse_objects(moved_alias_str);

	// 上レイヤーのオブジェクトを探す
	OBJECT_LAYER_FRAME source_lf = {};
	OBJECT_HANDLE source_obj = find_object_above(edit, selected_lf, source_lf);
	if (!source_obj) return;

	const char* source_alias_c = edit->get_object_alias(source_obj);
	std::string source_alias = source_alias_c ? source_alias_c : std::string();
	auto source_objs = parse_objects(source_alias);

	// ログ: 結合先オブジェクトのエイリアス
	if (logger) {
		logger->verbose(logger, utf8_to_wide(std::string("[merge] source_alias:")).c_str());
		logger->verbose(logger, utf8_to_wide(source_alias).c_str());
	}

	// 移動対象を結合元オブジェクトの末尾に追加
	for (auto& f : moved_filters) source_objs.push_back(f);

    auto merged_alias_str = extract_object_header(source_alias) + rebuild_alias(source_objs, 0, 0);

    // ログ: マージ後のエイリアス
	if (logger) {
		logger->verbose(logger, utf8_to_wide(std::string("[merge] merged_alias_str:")).c_str());
		logger->verbose(logger, utf8_to_wide(merged_alias_str).c_str());
	}

	// 結合対象のオブジェクトを削除・配置
	edit->delete_object(source_obj);
	edit->delete_object(obj);
	auto merged_obj = edit->create_object_from_alias(
		merged_alias_str.c_str(),
		source_lf.layer,
		source_lf.start,
		source_lf.end - source_lf.start
	);
  if (!merged_obj) {
		// ログ: 結合失敗
		if (logger) {
			logger->warn(logger, utf8_to_wide(std::string("[merge] create merged_obj failed")).c_str());
			logger->verbose(logger, utf8_to_wide(merged_alias_str).c_str());
		}
		try_recover_objects(edit, source_alias, source_lf, selected_alias, selected_lf, merged_alias_str);
		return;
	}
	else {
		if (logger) {
			logger->verbose(logger, utf8_to_wide(std::string("[merge] merged_obj created")).c_str());
		}
	}

    // 新しい選択オブジェクトの内容をパースして再作成の要否を判定
	auto new_selected_objs = parse_objects(new_selected_alias_str);
	// 新しいエイリアスの構造に基づいてフィルタ開始インデックスを再計算する
	int new_filter_start_idx = 0;
	if (!new_selected_objs.empty()) {
		new_filter_start_idx = calc_start_index(new_selected_objs, true);
	}
	// 元オブジェクトの再作成有無に応じてフォーカスを設定
	if (logger) {
		logger->verbose(logger, utf8_to_wide(std::string("[merge] new_selected_objs.count=" + std::to_string(new_selected_objs.size()))).c_str());
		logger->verbose(logger, utf8_to_wide(std::string("[merge] old_filter_start_idx=" + std::to_string(filter_start_idx))).c_str());
		logger->verbose(logger, utf8_to_wide(std::string("[merge] new_filter_start_idx=" + std::to_string(new_filter_start_idx))).c_str());
	}
	if (new_selected_objs.size() > new_filter_start_idx) {
		auto new_selected_obj = edit->create_object_from_alias(
			new_selected_alias_str.c_str(),
			selected_lf.layer,
			selected_lf.start,
			selected_lf.end - selected_lf.start
		);
		if (new_selected_obj) {
			edit->set_focus_object(new_selected_obj);
			if (logger) logger->verbose(logger, utf8_to_wide(std::string("[merge] recreated selected_obj")).c_str());
		}
		else {
			logger->warn(logger, config->translate(config, L"元オブジェクトの作成に失敗しました。"));
		}
	}
	else {
		// フィルタがなくなったため元オブジェクトを再作成しない
		if (logger) logger->verbose(logger, utf8_to_wide(std::string("[merge] selected_obj had no remaining filters and was not recreated")).c_str());
		edit->set_focus_object(merged_obj);
	}
}


/// オブジェクトメニュー「上のオブジェクトへ先頭フィルタを結合」
/// 選択中オブジェクトの"１番目のフィルタのみ"を上レイヤーのオブジェクトに結合する
static void __cdecl merge_head_filters_callback(EDIT_SECTION* edit) {
	int sel_num = edit->get_selected_object_num();
	int i = 0;
	do {
		OBJECT_HANDLE selected_obj = get_target_object(edit, i++);
		if (!selected_obj) return;

		// 先頭フィルタのみを結合するため、ACT_HEAD を指定して do_merge_filters に委譲する
		do_merge_filters(edit, selected_obj, nullptr, ACT_HEAD);
	} while (i < sel_num);
}

// ---------------------------------------------------------------------------
// コールバック関数
// ---------------------------------------------------------------------------

/// オブジェクトメニュー・編集メニューのオーバーロード
static void __cdecl edit_menu_callback(void* param) {
	if (!edit_handle) return;

	int enc = static_cast<int>(reinterpret_cast<intptr_t>(param));
	int group = (enc >> 8) & 0xff;
	int action = enc & 0xff;

	ItemCallData* d = new ItemCallData();
	d->group = group;
	d->action = action;

	edit_handle->call_edit_section_param(d, [](void* param, EDIT_SECTION* edit) {

		ItemCallData* d = static_cast<ItemCallData*>(param);
		int sel_num = edit->get_selected_object_num();
		int i = 0;
		OBJECT_HANDLE obj = get_target_object(edit, i++);

		do {
			if (d->group == G_GROUP) {
				do_split_filters_for_group(edit, obj, nullptr, d->action);
			}
			else if (d->group == G_COMP) {
				do_split_filters_for_composite(edit, obj, nullptr, d->action);
			}
			else if (d->group == G_MERGE) {
				do_merge_filters(edit, obj, nullptr, d->action);
			}
			else {
				do_split_filters(edit, obj, nullptr, d->action);
			}
		} while (i < sel_num);

		delete d;
	});


}

/// オブジェクト編集：設定項目メニューのオーバーロード
static void __cdecl object_item_menu_callback(void* param, OBJECT_HANDLE object, LPCWSTR effect, LPCWSTR /*item*/) {
	if (!edit_handle) return;

	int enc = static_cast<int>(reinterpret_cast<intptr_t>(param));
	int group = (enc >> 8) & 0xff;
	int action = enc & 0xff;

	ItemCallData* d = new ItemCallData();
	d->group = group;
	d->action = action;
	d->object = object;
	d->effect = effect;

	edit_handle->call_edit_section_param(d, [](void* param, EDIT_SECTION* edit) {
		ItemCallData* d = static_cast<ItemCallData*>(param);
        if (d->group == G_GROUP) {
			do_split_filters_for_group(edit, d->object, d->effect, d->action);
		}
		else if (d->group == G_COMP) {
			do_split_filters_for_composite(edit, d->object, d->effect, d->action);
		}
		else if (d->group == G_MERGE) {
			do_merge_filters(edit, d->object, d->effect, d->action);
		}
		else {
			do_split_filters(edit, d->object, d->effect, d->action);
		}
		delete d;
		});
}


/// プロジェクトを読み込んだときの処理
/// 回転中心@Basic_S スクリプトの有無を判定する
static void on_project_load(PROJECT_FILE* project) {
	if (!edit_handle) return;
	g_has_basic_s = false;

	edit_handle->enum_module_info(&g_has_basic_s,
		[](void* param, MODULE_INFO* info) {
			if (!param || !info || !info->name) return;
			if (info->type != MODULE_INFO::TYPE_SCRIPT_FILTER) return;

			if (wcsstr(info->name, L"回転中心@Basic_S") == nullptr &&
				(!info->information || wcsstr(info->information, L"回転中心@Basic_S") == nullptr)) {
				return;
			}

			*static_cast<bool*>(param) = true;
		}
	);
}


///	ログ出力機能初期化
EXTERN_C __declspec(dllexport) void InitializeLogger(LOG_HANDLE* handle) {
	logger = handle;
}


///	設定関連初期化
EXTERN_C __declspec(dllexport) void InitializeConfig(CONFIG_HANDLE* handle) {
	config = handle;

	Plugin_Name = config->translate(config, PLUGIN_NAME);
	Plugin_Title = Plugin_Name + L" " + PLUGIN_VERSION;

	LPCWSTR info_fmt = config->translate(config, L"%ls %ls (テスト済: %ls) by Garech");
	wchar_t info_buf[512];
	std::swprintf(info_buf, 512, info_fmt, Plugin_Name.c_str(), PLUGIN_VERSION, TESTED_BETA);
	Plugin_Info = info_buf;
}


/// プラグインDLL初期化
EXTERN_C __declspec(dllexport) bool InitializePlugin(DWORD version) {
	if (version < TESTED_BETA_NO) {
		wchar_t msg[512];
		std::swprintf(msg, 512, config->translate(config, L"%lsを動作させるためには、AviUtl2 %lsが必要です。\nAviUtl2を更新してください。"), Plugin_Name.c_str(), TESTED_BETA);
		MessageBox(get_aviutl2_window(), msg, Plugin_Title.c_str(), MB_ICONWARNING);
		return false;
	}
	return true;
}


/// プラグイン登録
EXTERN_C __declspec(dllexport) void RegisterPlugin(HOST_APP_TABLE* host) {
	host->set_plugin_information(Plugin_Info.c_str());
	// オブジェクトメニューを登録
	std::wstring top_split = config->translate(config, L"フィルタ分離");
	std::wstring top_group = config->translate(config, L"フィルタ分離（グループ制御）");
	std::wstring top_comp = config->translate(config, L"フィルタ分離（画像合成）");
	std::wstring top_basic = config->translate(config, L"基本効果分離");
	std::wstring top_merge = config->translate(config, L"上のオブジェクトへフィルタ結合");
	std::wstring top_merge_head = config->translate(config, L"上のオブジェクトへ先頭フィルタを結合");

	// オブジェクトメニュー項目をベクターに保存
	g_registered_menu_names.push_back(top_split + L"\\" + top_split);
	g_registered_menu_names.push_back(top_split + L"\\" + top_group);
	g_registered_menu_names.push_back(top_split + L"\\" + top_comp);
	g_registered_menu_names.push_back(top_split + L"\\" + top_basic);
	g_registered_menu_names.push_back(top_split + L"\\" + top_merge);
	g_registered_menu_names.push_back(top_split + L"\\" + top_merge_head);

	// encode param: (group << 8) | action
	auto enc = [](int group, int action) -> void* {
		return reinterpret_cast<void*>(static_cast<intptr_t>((group << 8) | (action & 0xff)));
	};

	// 登録（ベクター内の文字列ポインタを渡す）
	host->register_object_menu_param(g_registered_menu_names[0].c_str(), enc(G_SPLIT, ACT_ALL), edit_menu_callback);
	host->register_object_menu_param(g_registered_menu_names[1].c_str(), enc(G_GROUP, ACT_ALL), edit_menu_callback);
	host->register_object_menu_param(g_registered_menu_names[2].c_str(), enc(G_COMP, ACT_ALL), edit_menu_callback);
	host->register_object_menu(g_registered_menu_names[3].c_str(), split_basic_effect_callback);
	host->register_object_menu_param(g_registered_menu_names[4].c_str(), enc(G_MERGE, ACT_ALL), edit_menu_callback);
	host->register_object_menu_param(g_registered_menu_names[5].c_str(), enc(G_MERGE, ACT_HEAD), edit_menu_callback);

	// 編集メニューを登録
	host->register_edit_menu_param(g_registered_menu_names[0].c_str(), enc(G_SPLIT, ACT_ALL), edit_menu_callback);
	host->register_edit_menu_param(g_registered_menu_names[1].c_str(), enc(G_GROUP, ACT_ALL), edit_menu_callback);
	host->register_edit_menu_param(g_registered_menu_names[2].c_str(), enc(G_COMP, ACT_ALL), edit_menu_callback);
	host->register_edit_menu(g_registered_menu_names[3].c_str(), split_basic_effect_callback);
	host->register_edit_menu_param(g_registered_menu_names[4].c_str(), enc(G_MERGE, ACT_ALL), edit_menu_callback);
	host->register_edit_menu_param(g_registered_menu_names[5].c_str(), enc(G_MERGE, ACT_HEAD), edit_menu_callback);

	// オブジェクト編集(項目)メニューを登録
	size_t idx_item = g_registered_menu_names.size();
	g_registered_menu_names.push_back(top_split + L"\\全フィルタを分離");
	g_registered_menu_names.push_back(top_split + L"\\このフィルタを分離");
	g_registered_menu_names.push_back(top_split + L"\\このフィルタ以前を分離");
	g_registered_menu_names.push_back(top_split + L"\\このフィルタ以降を分離");
	g_registered_menu_names.push_back(top_split + L"\\基本効果分離");

	g_registered_menu_names.push_back(top_group + L"\\全フィルタを分離");
	g_registered_menu_names.push_back(top_group + L"\\このフィルタを分離");
	g_registered_menu_names.push_back(top_group + L"\\このフィルタ以前を分離");
	g_registered_menu_names.push_back(top_group + L"\\このフィルタ以降を分離");

	g_registered_menu_names.push_back(top_comp + L"\\全フィルタを分離");
	g_registered_menu_names.push_back(top_comp + L"\\このフィルタを分離");
	g_registered_menu_names.push_back(top_comp + L"\\このフィルタ以前を分離");
	g_registered_menu_names.push_back(top_comp + L"\\このフィルタ以降を分離");

	std::wstring merge_label = config->translate(config, L"フィルタ結合");
	g_registered_menu_names.push_back(merge_label + L"\\全フィルタを上のオブジェクトへ結合");
	g_registered_menu_names.push_back(merge_label + L"\\このフィルタを上のオブジェクトへ結合");
	g_registered_menu_names.push_back(merge_label + L"\\このフィルタ以前を上のオブジェクトへ結合");
	g_registered_menu_names.push_back(merge_label + L"\\このフィルタ以降を上のオブジェクトへ結合");

    host->register_object_item_menu_param(g_registered_menu_names[idx_item + 0].c_str(), true, enc(G_SPLIT, ACT_ALL), object_item_menu_callback);
	host->register_object_item_menu_param(g_registered_menu_names[idx_item + 1].c_str(), true, enc(G_SPLIT, ACT_THIS), object_item_menu_callback);
	host->register_object_item_menu_param(g_registered_menu_names[idx_item + 2].c_str(), true, enc(G_SPLIT, ACT_BEFORE), object_item_menu_callback);
	host->register_object_item_menu_param(g_registered_menu_names[idx_item + 3].c_str(), true, enc(G_SPLIT, ACT_AFTER), object_item_menu_callback);
	host->register_object_item_menu(g_registered_menu_names[idx_item + 4].c_str(), true, split_basic_effect_callback);

	host->register_object_item_menu_param(g_registered_menu_names[idx_item + 5].c_str(), true, enc(G_GROUP, ACT_ALL), object_item_menu_callback);
	host->register_object_item_menu_param(g_registered_menu_names[idx_item + 6].c_str(), true, enc(G_GROUP, ACT_THIS), object_item_menu_callback);
	host->register_object_item_menu_param(g_registered_menu_names[idx_item + 7].c_str(), true, enc(G_GROUP, ACT_BEFORE), object_item_menu_callback);
	host->register_object_item_menu_param(g_registered_menu_names[idx_item + 8].c_str(), true, enc(G_GROUP, ACT_AFTER), object_item_menu_callback);

	host->register_object_item_menu_param(g_registered_menu_names[idx_item + 9].c_str(), true, enc(G_COMP, ACT_ALL), object_item_menu_callback);
	host->register_object_item_menu_param(g_registered_menu_names[idx_item + 10].c_str(), true, enc(G_COMP, ACT_THIS), object_item_menu_callback);
	host->register_object_item_menu_param(g_registered_menu_names[idx_item + 11].c_str(), true, enc(G_COMP, ACT_BEFORE), object_item_menu_callback);
	host->register_object_item_menu_param(g_registered_menu_names[idx_item + 12].c_str(), true, enc(G_COMP, ACT_AFTER), object_item_menu_callback);

	host->register_object_item_menu_param(g_registered_menu_names[idx_item + 13].c_str(), true, enc(G_MERGE, ACT_ALL), object_item_menu_callback);
	host->register_object_item_menu_param(g_registered_menu_names[idx_item + 14].c_str(), true, enc(G_MERGE, ACT_THIS), object_item_menu_callback);
	host->register_object_item_menu_param(g_registered_menu_names[idx_item + 15].c_str(), true, enc(G_MERGE, ACT_BEFORE), object_item_menu_callback);
	host->register_object_item_menu_param(g_registered_menu_names[idx_item + 16].c_str(), true, enc(G_MERGE, ACT_AFTER), object_item_menu_callback);
	host->register_project_load_handler(on_project_load);

	edit_handle = host->create_edit_handle();
    // エフェクト名リストを動的に取得
	OUTPUT_SECTION_LIST.clear();
	NON_OUTPUT_SECTION_OBJECT_LIST.clear();
	if (edit_handle) {
		edit_handle->enum_effect_name(nullptr, collect_effect_name);
	}
}