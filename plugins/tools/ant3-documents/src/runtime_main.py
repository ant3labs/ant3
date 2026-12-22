if __name__ == "__main__":
    try:
        result = handler(json.load(sys.stdin))
        payload = json.dumps(result, allow_nan=False, default=str)
        check(
            len(payload) < (45000000 if "artifact" in result else 10000000),
            "output_too_large",
        )
        print(payload)
    except (ImportError, FileNotFoundError):
        print(json.dumps({"error": "file_backend_unavailable"}))
    except Exception as exc:
        code = (
            str(exc)
            if type(exc) is ValueError and str(exc).replace("_", "").isalpha()
            else "file_processing_failed"
        )
        print(json.dumps({"error": code[:80]}))
