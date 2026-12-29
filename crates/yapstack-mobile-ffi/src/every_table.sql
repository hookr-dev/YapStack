-- A small library with rows in every table and the values real ones have: missing and empty
-- text, other scripts and emoji, very long text, bytes, negative and very large whole numbers,
-- fractions, hidden and deleted segments, and links between tables. The rows deleted at the end
-- leave gaps in the row numbers.
INSERT INTO folders (id, name, parent_id, sort_order, icon, color, description) VALUES
  ('f0', 'To delete', NULL, 0, NULL, NULL, NULL),
  ('f1', 'Arbeit – Größe 📁', NULL, -3, 'briefcase', '#ff8800', ''),
  ('f2', '', 'f1', 9007199254740993, NULL, NULL, 'Inside the first'),
  ('f3', '仕事', 'f2', 1, '🗂️', NULL, NULL);
INSERT INTO sessions (id, title, created_at, updated_at, source, status, duration_seconds,
    total_segments, folder_id, is_pinned, pinned_at, session_type, wav_file_path,
    wav_duration_seconds, sort_order, recording_device_id) VALUES
  ('s0', 'To delete', '2026-01-01 00:00:00', '2026-01-01 00:00:00', 'Mixed', 'completed', 1, 1,
    NULL, 0, NULL, 'transcription', NULL, NULL, 0, NULL),
  ('s1', 'Résumé of «Q3» 🎙️👩‍👩‍👧', '2026-01-02 03:04:05', '2026-01-02T03:04:05.678Z', 'MicOnly',
    'completed', 3599.9999999, 5, 'f2', 1, '2026-02-01 00:00:00', 'transcription',
    '/a path/with ''quotes''.wav', 0.1, -1, 'device-1'),
  ('s2', '', '1999-12-31 23:59:59', '', 'Mixed', 'recording', NULL, 0, NULL, 0, NULL, 'manual',
    '', NULL, 9223372036854775807, NULL),
  ('s3', 'مرحبا بالعالم', '2026-01-03 00:00:00', '2026-01-03 00:00:00', 'SystemOnly',
    'interrupted', 0, -1, 'f3', 0, NULL, 'transcription', NULL, 1e-9, 0, '');
INSERT INTO segments (id, session_id, source, text, audio_offset_seconds, chunk_duration_seconds,
    confidence, created_at, chunk_index, original_text, edited_at, deleted_at, hidden, speaker_id,
    auto_hidden_by, keep_visible) VALUES
  ('g0', 's0', 'Mic', 'goes with its session', 0, 1, 1, '2026-01-01', 0, NULL, NULL, NULL, 0, NULL, NULL, NULL),
  ('z1', 's1', 'Mic', 'こんにちは、世界 🌍', 0.1, 7.300000000000001, 0.3333333333333333, '2026-01-02', 0,
    'こんにちは世界', '2026-01-04 10:00:00', NULL, 0, 1, NULL, 1),
  ('b2', 's1', 'System', '', 7.4, 0, 0, '2026-01-02', 1, '', NULL, NULL, 0, -1, NULL, 0),
  ('m3', 's1', 'Mic', 'deleted by hand', 8, 2, 1, '2026-01-02', 2, NULL, NULL, '2026-01-05 00:00:00', 0, 0, NULL, NULL),
  ('a4', 's1', 'Mic', 'hidden as an echo', 10, 2, 1, '2026-01-02', 3, NULL, NULL, NULL, 1, NULL, 'echo', NULL),
  ('x5', 's1', 'Mic', 'two' || char(10) || 'lines' || char(9) || 'and a "quote"', 123456.789, 1e10, 1, '2026-01-02',
    -4, NULL, NULL, NULL, 0, 4294967296, NULL, NULL),
  ('c6', 's3', 'Mic', replace(hex(zeroblob(100000)), '00', 'é🙂 '), -0.5, 1, 1, '2026-01-03', 0, NULL, NULL, NULL, 0, NULL, NULL, NULL);
INSERT INTO notes (id, session_id, content, updated_at) VALUES
  ('n0', 's0', '<p>goes with its session</p>', '2026-01-01'),
  ('n1', 's1', '<h1>Überschrift</h1><p>✅ &amp; <strong>naïve</strong></p>', '2026-01-02'),
  ('n2', 's2', '', '2026-01-02'),
  ('n3', 's3', replace(hex(zeroblob(50000)), '00', '<p>长文本</p>'), '2026-01-03');
INSERT INTO note_versions (id, note_id, content, created_at) VALUES
  ('v0', 'n0', 'goes with its note', '2026-01-01'),
  ('v1', 'n1', '<p>früher</p>', '2026-01-02 00:00:01'),
  ('v2', 'n1', '', '2026-01-02 00:00:02');
INSERT INTO session_folders (session_id, folder_id, created_at) VALUES
  ('s0', 'f1', '2026-01-01'), ('s1', 'f2', '2026-01-02'), ('s1', 'f1', ''), ('s3', 'f0', '2026-01-03'),
  ('s3', 'f3', '2026-01-03');
INSERT INTO tags (id, name, color, created_at) VALUES
  ('t0', 'to delete', NULL, '2026-01-01'), ('t1', 'Ärger', '#000', '2026-01-02'),
  ('t2', '🔥', NULL, '2026-01-02'), ('t3', '', '', '');
INSERT INTO session_tags (session_id, tag_id, source, confidence, created_at) VALUES
  ('s1', 't0', 'manual', NULL, '2026-01-02'), ('s1', 't2', 'ai', 0.87654321, '2026-01-02'),
  ('s1', 't1', 'manual', NULL, '2026-01-02'), ('s2', 't2', '', 1, '2026-01-02');
INSERT INTO session_audio_parts (id, session_id, part_index, file_path, format, duration_seconds,
    sample_rate, created_at) VALUES
  ('p0', 's0', 0, 'gone.wav', 'wav', 1, 16000, '2026-01-01'),
  ('p2', 's1', 1, 'Aufnahme ü.mp3', 'mp3', 0.0625, 48000, '2026-01-02'),
  ('p1', 's1', 0, '', 'wav', 1800.5, -1, '2026-01-02');
INSERT INTO chat_messages (id, context_key, session_id, role, content, action, created_at,
    tool_calls, send_id, sequence, tool_call_id, observation, status) VALUES
  ('m0', 's0', 's0', 'user', 'goes with its session', NULL, '2026-01-01', NULL, NULL, NULL, NULL, NULL, NULL),
  ('m2', 's1', 's1', 'assistant', 'Voilà 🎉', 'summarize', '2026-01-02',
    '[{"id":"c1","args":{"q":"ß"}}]', 'send-1', 9223372036854775807, 'c1', x'00ff10c328', 'done'),
  ('m1', 'global', NULL, 'user', '', NULL, '2026-01-02', '', '', -9223372036854775808, NULL, '', '');
INSERT INTO chat_context_settings (context_key, profile_id, updated_at, model_ref) VALUES
  ('k0', 'to delete', '', NULL), ('global', NULL, '2026-01-02', NULL), ('s1', 'profil-é', '', 'model/1');
INSERT INTO dictation_history (id, slot_id, slot_name, input_text, output_text, ai_enabled,
    ai_prompt, output_action, wav_file_path, wav_duration_seconds, session_id, created_at,
    recording_device_type) VALUES
  ('d0', '1', 'To delete', '', '', 0, NULL, 'paste', NULL, NULL, NULL, '2026-01-01', NULL),
  ('d2', '2', 'Größe', 'um, 你好', '你好。', 1, 'Fix it — kindly', 'copy', 'd.wav', 2.5, 's1', '2026-01-02', 'iphone'),
  ('d1', '', '', '', '', 0, '', 'paste', '', 0, 'a session deleted long ago', '', NULL);
INSERT INTO shares (id, folder_id, shared_with_email, permission, created_at, expires_at) VALUES
  ('h0', 'f0', NULL, 'viewer', '2026-01-01', NULL),
  ('h2', 'f1', 'jörg@example.com', 'editor', '2026-01-02', '2027-01-01'),
  ('h1', 'f3', '', '', '2026-01-02', '');
DELETE FROM sessions WHERE id = 's0';
DELETE FROM folders WHERE id = 'f0';
DELETE FROM tags WHERE id = 't0';
DELETE FROM segments WHERE id = 'b2';
DELETE FROM chat_context_settings WHERE context_key = 'k0';
DELETE FROM dictation_history WHERE id = 'd0';
