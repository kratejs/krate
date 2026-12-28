//! Opens pages of a built site with all scripts compiled in. For each page: what its scripts
//! logged, and the page as HTML in <out>/<page>.html.
use krate_js_rt::rt::ModInfo;
use krate_js_rt::{Cx, Vm};
static MODULES: &[&ModInfo] = &[
    &js_inline_1465a55a15::MOD,
    &js_inline_72bef4fff9::MOD,
    &js_inline_794b5f33a2::MOD,
    &js_inline_8407940c65::MOD,
    &js_404_Cn03QFAF::MOD,
    &js__layout_CQgmiyaC::MOD,
    &js_aside_DcPaVtaz::MOD,
    &js_benchmarks_DKqrmTOX::MOD,
    &js_blog__slug___blog_hydration_without_react_uqUSURYu::MOD,
    &js_blog_index_DSQWmZAX::MOD,
    &js_changelog_C_QAV5E5::MOD,
    &js_code_CXRSFpdj::MOD,
    &js_data_BORiwwts::MOD,
    &js_demo_CurPTEZK::MOD,
    &js_demo_page_Djidj3q5::MOD,
    &js_demos_BvRk9kiK::MOD,
    &js_demos_canvas_BMu1skdG::MOD,
    &js_demos_chart_DblZn2Z_::MOD,
    &js_demos_compiled_CIFD7RDG::MOD,
    &js_demos_context_DDLN4pOZ::MOD,
    &js_demos_css_signals_DgcurLbw::MOD,
    &js_demos_data_tiRSfMfh::MOD,
    &js_demos_form_DvCNQyXG::MOD,
    &js_demos_index_CX6VTdXe::MOD,
    &js_demos_overlays_DeaH9Vtw::MOD,
    &js_demos_reactivity_BeZ2VZYc::MOD,
    &js_demos_tasks_D_W0ehNU::MOD,
    &js_demos_transitions__id___demos_transitions_dusk_zCCbieEt::MOD,
    &js_demos_transitions_B11GyWV7::MOD,
    &js_globe_entry_BvEfOuZQ::MOD,
    &js_index_BTdPZqGr::MOD,
    &js_kit_BvRk9kiK::MOD,
    &js_krate_boot_DIk2Y5ej::MOD,
    &js_krate_docs_docs_Cws8hWM_::MOD,
    &js_krate_docs_docs_categories_features_Dk3oj_q8::MOD,
    &js_krate_docs_docs_categories_general_CFJHGaZI::MOD,
    &js_krate_docs_docs_cli_C6R7JJuU::MOD,
    &js_krate_docs_docs_configuration_Cb5VHWfo::MOD,
    &js_krate_docs_docs_contributing__HUx8d_W::MOD,
    &js_krate_docs_docs_contributing_architecture_BSyjTI5m::MOD,
    &js_krate_docs_docs_contributing_docs_DOZlxAl_::MOD,
    &js_krate_docs_docs_contributing_rendering_CRgyFsYF::MOD,
    &js_krate_docs_docs_core_concepts_BjEgOpR6::MOD,
    &js_krate_docs_docs_core_concepts_browser_support_DfOmJa3l::MOD,
    &js_krate_docs_docs_core_concepts_component_tiers_DG0l72ym::MOD,
    &js_krate_docs_docs_core_concepts_css_signals_IJA_nylx::MOD,
    &js_krate_docs_docs_core_concepts_markdown_CLOYqU6c::MOD,
    &js_krate_docs_docs_core_concepts_reactivity_DR9tyJk_::MOD,
    &js_krate_docs_docs_core_concepts_rendering_me_5iq9u::MOD,
    &js_krate_docs_docs_core_concepts_routing_HeJkC1uT::MOD,
    &js_krate_docs_docs_core_concepts_styling_BOhm50np::MOD,
    &js_krate_docs_docs_features_3d_D7H_27oz::MOD,
    &js_krate_docs_docs_features_UfzjrUxJ::MOD,
    &js_krate_docs_docs_features_analytics_CBYleTQl::MOD,
    &js_krate_docs_docs_features_api_routes_Dv_nboaR::MOD,
    &js_krate_docs_docs_features_authentication_xBCnqzWG::MOD,
    &js_krate_docs_docs_features_built_in_components_CWKc2jTI::MOD,
    &js_krate_docs_docs_features_data_fetching_BUZgSJ5Y::MOD,
    &js_krate_docs_docs_features_environment_variables_DcPBZPDN::MOD,
    &js_krate_docs_docs_features_go_components_Cd7cugPS::MOD,
    &js_krate_docs_docs_features_http_headers_DQRgM8B_::MOD,
    &js_krate_docs_docs_features_image_optimization_DXBeXKD7::MOD,
    &js_krate_docs_docs_features_konva_DLxUiSqI::MOD,
    &js_krate_docs_docs_features_llms_txt_DCpYdqxY::MOD,
    &js_krate_docs_docs_features_mcp_CVRtth6y::MOD,
    &js_krate_docs_docs_features_metadata_CGOPSxRS::MOD,
    &js_krate_docs_docs_features_metadata_routes_BFMzEMjX::MOD,
    &js_krate_docs_docs_features_middleware_C3An_oIM::MOD,
    &js_krate_docs_docs_features_motion_D35_mm_g::MOD,
    &js_krate_docs_docs_features_plugins_DqvC0qyv::MOD,
    &js_krate_docs_docs_features_quality_checks_Bh5kYC4b::MOD,
    &js_krate_docs_docs_features_redirects_rewrites_BoHuYEtT::MOD,
    &js_krate_docs_docs_features_rust_api_routes_EHbCpTFO::MOD,
    &js_krate_docs_docs_features_search_CjT1UZAz::MOD,
    &js_krate_docs_docs_features_server_components_CImnRQWS::MOD,
    &js_krate_docs_docs_features_smooth_scroll_CqVYj_1R::MOD,
    &js_krate_docs_docs_features_source_locations_CbYzrqtK::MOD,
    &js_krate_docs_docs_features_three_BXlMjQKg::MOD,
    &js_krate_docs_docs_features_typed_routes_Dh0cnIFH::MOD,
    &js_krate_docs_docs_getting_started_C2KL8jGz::MOD,
    &js_krate_docs_docs_guides_BR2BJcoZ::MOD,
    &js_krate_docs_docs_guides_agent_eval_BM_giJeX::MOD,
    &js_krate_docs_docs_guides_benchmarks_hA26oIok::MOD,
    &js_krate_docs_docs_guides_caching_and_revalidation_C_B9M9Ca::MOD,
    &js_krate_docs_docs_guides_code_highlighting_XPX0ogYg::MOD,
    &js_krate_docs_docs_guides_compatibility_BzwPpm8X::MOD,
    &js_krate_docs_docs_guides_compile_time_evaluation_BxYie8fG::MOD,
    &js_krate_docs_docs_guides_creating_plugins_CRLNW45W::MOD,
    &js_krate_docs_docs_guides_css_signals_cookbook_CXMEasdK::MOD,
    &js_krate_docs_docs_guides_css_signals_errors_srMw_jnW::MOD,
    &js_krate_docs_docs_guides_customizing_docs_CLStdNh6::MOD,
    &js_krate_docs_docs_guides_deployment__4idFY1s::MOD,
    &js_krate_docs_docs_guides_error_handling_0DlAr7q8::MOD,
    &js_krate_docs_docs_guides_internationalization_Bqw7FzNz::MOD,
    &js_krate_docs_docs_guides_labs_Ca9KAxyH::MOD,
    &js_krate_docs_docs_guides_migrating_from_nextjs_DVtuM1ZR::MOD,
    &js_krate_docs_docs_guides_migrating_from_vite_M95xGYQJ::MOD,
    &js_krate_docs_docs_guides_migration_page_load_BQq9sKNA::MOD,
    &js_krate_docs_docs_guides_playground_D69KNS_2::MOD,
    &js_krate_docs_docs_guides_react_compatibility_DhNUCXAM::MOD,
    &js_krate_docs_docs_guides_recipes_xdizfAD3::MOD,
    &js_krate_docs_docs_guides_safe_fixes_BsSpAcFj::MOD,
    &js_krate_docs_docs_guides_self_hosting_BArAAPAD::MOD,
    &js_krate_docs_docs_guides_server_actions_ChcIc4Js::MOD,
    &js_krate_docs_docs_guides_testing_C8nzMGA6::MOD,
    &js_krate_docs_docs_guides_theming_B_8N6PuK::MOD,
    &js_krate_docs_docs_guides_troubleshooting_CQV0O_HE::MOD,
    &js_krate_docs_docs_guides_typescript_setup_3N78qldB::MOD,
    &js_krate_docs_docs_guides_upgrading_dvZFxFOI::MOD,
    &js_krate_docs_docs_guides_version_matrix_1yHhyJxV::MOD,
    &js_krate_docs_docs_native_D0iRP4w6::MOD,
    &js_krate_docs_docs_native_accessibility_BwTEAESG::MOD,
    &js_krate_docs_docs_native_app_json_CDfyRPxr::MOD,
    &js_krate_docs_docs_native_benchmarks_DD3rfsD9::MOD,
    &js_krate_docs_docs_native_build_functions_p3DpRupd::MOD,
    &js_krate_docs_docs_native_dev_Cv_vAoTF::MOD,
    &js_krate_docs_docs_native_distribution_B0CTVrkj::MOD,
    &js_krate_docs_docs_native_files_GegBXdsI::MOD,
    &js_krate_docs_docs_native_from_electron_D1xo4nLZ::MOD,
    &js_krate_docs_docs_native_from_tauri_DQzeWewQ::MOD,
    &js_krate_docs_docs_native_getting_started_1GFgnhgm::MOD,
    &js_krate_docs_docs_native_go_host__J_HIxSQ::MOD,
    &js_krate_docs_docs_native_host_code_DZ6ymxRu::MOD,
    &js_krate_docs_docs_native_media_BYMLe9ze::MOD,
    &js_krate_docs_docs_native_memory_BDDwDVjp::MOD,
    &js_krate_docs_docs_native_packaging_CSeiIaZa::MOD,
    &js_krate_docs_docs_native_plugins_BfYQ6Mnj::MOD,
    &js_krate_docs_docs_native_processes_C5PN8Ut1::MOD,
    &js_krate_docs_docs_native_release_Cq2GKj1R::MOD,
    &js_krate_docs_docs_native_remote_BQz1bOnC::MOD,
    &js_krate_docs_docs_native_renderer_BJ4ND_Ia::MOD,
    &js_krate_docs_docs_native_runtimes_OITAO_VD::MOD,
    &js_krate_docs_docs_native_sdk_PMmoRl7_::MOD,
    &js_krate_docs_docs_native_sdk_ui_CroYyGsq::MOD,
    &js_krate_docs_docs_native_signing_BAL9I3Sr::MOD,
    &js_krate_docs_docs_native_system_Cu5_04AO::MOD,
    &js_krate_docs_docs_native_testing_C4YAk5Yt::MOD,
    &js_krate_docs_docs_native_updater_BQ5xCi9h::MOD,
    &js_krate_docs_docs_native_views_ClWTRX_2::MOD,
    &js_krate_docs_docs_native_webcontents_SkZ5Z7T_::MOD,
    &js_krate_docs_docs_native_window_chrome_CmgBrDXI::MOD,
    &js_krate_docs_docs_reference_B9OUO_b_::MOD,
    &js_krate_docs_docs_reference_api_runtime_compat_C94to6jq::MOD,
    &js_krate_docs_docs_reference_component_library_CG_ehKwU::MOD,
    &js_krate_docs_docs_reference_config_B9DAw3L8::MOD,
    &js_krate_docs_docs_reference_css_signals_CGsSxaU7::MOD,
    &js_krate_docs_docs_reference_diagnostics_l5JxeBPE::MOD,
    &js_krate_docs_docs_reference_runtime_api_DEz5DiK4::MOD,
    &js_krate_docs_docs_tags_docfind_CKMFUsQ6::MOD,
    &js_krate_docs_docs_tags_homepage_b1fS1BZ9::MOD,
    &js_krate_docs_docs_tags_install__2t5ItQF::MOD,
    &js_krate_docs_docs_tags_overview_CKocLn_e::MOD,
    &js_krate_docs_docs_tags_pagefind_D6QHP5ac::MOD,
    &js_krate_docs_docs_tags_scaffold_6I5lXgO8::MOD,
    &js_krate_docs_docs_tags_search_doGohlk_::MOD,
    &js_krate_docs_docs_tags_wasm_C1sgkU2N::MOD,
    &js_krate_router_Dy9Kd3qP::MOD,
    &js_layout_DnZmxH0_::MOD,
    &js_panes_prUrHq7l::MOD,
    &js_playground_BUBf5wil::MOD,
    &js_registry_DND9Z1Zk::MOD,
    &js_roadmap_DrdpAit_::MOD,
    &js_search_5JQMWxNI::MOD,
    &js_showcase_q2a8toss::MOD,
    &js_sources_DFk165ke::MOD,
    &js_why_mOvNm1DX::MOD,
];
/// The document in this program, or over the C border when BORDER is set.
fn over(host: krate_js_rt::doc_host::DocHost) -> Box<dyn krate_js_rt::abi::Host> {
    let host: Box<dyn krate_js_rt::abi::Host> = Box::new(host);
    if std::env::var_os("BORDER").is_none() { return host; }
    // SAFETY: the table was made here and is never freed.
    Box::new(unsafe { krate_js_rt::abi::RemoteHost::new(krate_js_rt::abi::serve_host(host)) })
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (root, page, out) = (&args[1], &args[2], &args[3]);
    let html = std::fs::read_to_string(format!("{root}/{page}")).unwrap();
    let mut o = krate_doc::Options::new(root, page.as_str());
    o.viewport = (1280, 800);
    let doc = krate_doc::Doc::open(&o).unwrap();
    let mut vm = Vm::new();
    let url = format!("{}/{}", krate_doc::ORIGIN, page.trim_end_matches("index.html"));
    vm.enter(|cx| {
        let host = krate_js_rt::doc_host::DocHost::new(doc, &url).unwrap();
        cx.open(over(host), MODULES);
        let order = std::fs::read_to_string(&args[4]).unwrap();
        let line = order.lines().find(|l| l.split(' ').next() == Some(page)).unwrap();
        for u in line.split(' ').skip(1) {
            match MODULES.iter().find(|m| m.url == u) {
                Some(m) => if cx.run_module(m).is_err() { cx.report(); },
                None => cx.log(format!("script not compiled in: {u}")),
            }
        }
        cx.loaded();
    });
    let start = std::time::Instant::now();
    while start.elapsed().as_millis() < 1500 {
        let wait = vm.enter(|cx| cx.turn(true));
        vm.collect();
        match wait { None => break, Some(w) if w > 0.0 => std::thread::sleep(std::time::Duration::from_millis(5)), _ => {} }
    }
    vm.enter(|cx| {
        let mut lines = cx.console.take(); lines.sort(); lines.dedup();
        for l in lines { println!("{page}: {l}"); }
        std::fs::write(out, cx.html()).unwrap();
    });
}
