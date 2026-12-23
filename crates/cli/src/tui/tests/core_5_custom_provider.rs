    #[test]
    fn custom_provider_asks_for_its_base_url_then_its_key() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut app = test_app();
        let index = Provider::ALL
            .iter()
            .position(|p| *p == Provider::Custom)
            .unwrap();
        app.overlay = Some(Overlay::Providers {
            picker: ListPicker::with_selected(Provider::ALL.len(), index),
        });
        press(&mut app, &tx, KeyCode::Enter);
        assert!(matches!(app.overlay, Some(Overlay::BaseUrl { .. })));

        // Not a URL: the prompt stays open and nothing is saved or sent.
        for c in "gateway".chars() {
            press(&mut app, &tx, KeyCode::Char(c));
        }
        press(&mut app, &tx, KeyCode::Enter);
        assert!(matches!(app.overlay, Some(Overlay::BaseUrl { .. })));
        assert_eq!(crate::config::stored_custom_provider().base_url, None);
        assert!(rx.try_recv().is_err());

        if let Some(Overlay::BaseUrl { input }) = app.overlay.as_mut() {
            *input = "https://gw.example/v1".into();
        }
        assert!(flat_lines(&live_lines(&app, 80)).contains("https://gw.example/v1"));
        press(&mut app, &tx, KeyCode::Enter);
        assert_eq!(
            crate::config::stored_custom_provider().base_url.as_deref(),
            Some("https://gw.example/v1")
        );
        // No key yet, so the key prompt follows.
        match &app.overlay {
            Some(Overlay::ApiKey { provider, .. }) => assert_eq!(*provider, Provider::Custom),
            _ => panic!("expected the api key prompt"),
        }
        for c in "sk-gw".chars() {
            press(&mut app, &tx, KeyCode::Char(c));
        }
        press(&mut app, &tx, KeyCode::Enter);
        match rx.try_recv() {
            Ok(WorkerCmd::SetProvider { provider, api_key }) => {
                assert_eq!(provider, Provider::Custom);
                assert_eq!(api_key.as_deref(), Some("sk-gw"));
            }
            other => panic!("expected SetProvider, got {:?}", other.is_ok()),
        }

        // Next time the saved endpoint and key switch directly.
        app.overlay = Some(Overlay::Providers {
            picker: ListPicker::with_selected(Provider::ALL.len(), index),
        });
        press(&mut app, &tx, KeyCode::Enter);
        assert!(app.overlay.is_none());
        assert!(matches!(
            rx.try_recv(),
            Ok(WorkerCmd::SetProvider {
                provider: Provider::Custom,
                api_key: None
            })
        ));
    }
