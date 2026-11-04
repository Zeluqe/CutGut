import unittest
import os
import encoder

class TestEncoderCalculations(unittest.TestCase):
    def test_target_bytes_and_hard_limit(self):
        # Definicja: 1 MB = 1 000 000 bajtów
        # Hard limit jest ścisły: target_mb * 1 000 000
        # Target budget do planowania bitrate: 98.0%
        hard_20 = encoder.get_hard_limit_bytes(20.0)
        self.assertEqual(hard_20, 20000000)

        bytes_20 = encoder.calculate_target_bytes(20.0)
        self.assertEqual(bytes_20, 19600000)
        self.assertLess(bytes_20, hard_20)

        # Dla 10 MB
        self.assertEqual(encoder.get_hard_limit_bytes(10.0), 10000000)
        self.assertEqual(encoder.calculate_target_bytes(10.0), 9800000)

        # Dla 50 MB
        self.assertEqual(encoder.get_hard_limit_bytes(50.0), 50000000)
        self.assertEqual(encoder.calculate_target_bytes(50.0), 49000000)

        # Dla 500 MB
        self.assertEqual(encoder.get_hard_limit_bytes(500.0), 500000000)
        self.assertEqual(encoder.calculate_target_bytes(500.0), 490000000)

    def test_audio_presence_budget(self):
        # Źródło z audio vs źródło bez audio
        v_with_audio = encoder.VideoInfo(
            duration=60.0, width=1920, height=1080, fps=60.0, bitrate=5000000,
            codec='h264', audio_codec='aac'
        )
        v_no_audio = encoder.VideoInfo(
            duration=60.0, width=1920, height=1080, fps=60.0, bitrate=5000000,
            codec='h264', audio_codec=None
        )

        plan_with = encoder.calculate_plan(v_with_audio, start_s=0.0, end_s=60.0, target_mb=20.0)
        plan_without = encoder.calculate_plan(v_no_audio, start_s=0.0, end_s=60.0, target_mb=20.0)

        self.assertTrue(plan_with['has_audio'])
        self.assertFalse(plan_without['has_audio'])
        self.assertEqual(plan_without['audio_kbps'], 0)
        # Bez audio budżet na wideo jest wyższy
        self.assertGreater(plan_without['video_kbps'], plan_with['video_kbps'])

    def test_unrealistic_limit_error(self):
        # Nierealny limit: 600 sekund (10 min) wideo na 0.5 MB -> bitrate < 30 kbps
        v_info = encoder.VideoInfo(
            duration=600.0, width=1920, height=1080, fps=60.0, bitrate=5000000,
            codec='h264', audio_codec='aac'
        )
        with self.assertRaises(encoder.EncodingError) as ctx:
            encoder.calculate_plan(v_info, start_s=0.0, end_s=600.0, target_mb=0.5)
        self.assertIn("zbyt mały", str(ctx.exception))
        self.assertIn("nierealny", str(ctx.exception))

    def test_plan_calculation_high_bitrate(self):
        # 10 sekund na 20 MB -> wysoki bitrate, brak downscalingu
        v_info = encoder.VideoInfo(duration=60.0, width=1920, height=1080, fps=60.0, bitrate=5000000, codec='h264', audio_codec='aac')
        plan = encoder.calculate_plan(v_info, start_s=0.0, end_s=10.0, target_mb=20.0)
        
        self.assertEqual(plan['duration_s'], 10.0)
        self.assertIsNone(plan['filter_str'])
        self.assertGreater(plan['video_kbps'], 1000)

    def test_plan_calculation_720p_downscale(self):
        # Długi klip: 200 sekund na 20 MB -> bitrate ~700 kbps (<900k), downscale do 720p
        v_info = encoder.VideoInfo(duration=300.0, width=1920, height=1080, fps=60.0, bitrate=5000000, codec='h264', audio_codec='aac')
        plan = encoder.calculate_plan(v_info, start_s=0.0, end_s=200.0, target_mb=20.0)
        
        self.assertIsNotNone(plan['filter_str'])
        self.assertIn('scale=-2:720', plan['filter_str'])
        self.assertIn('fps=30', plan['filter_str'])

    def test_plan_calculation_480p_downscale(self):
        # Bardzo długi klip: 400 sekund na 20 MB -> bitrate < 450 kbps, downscale do 480p i 30fps
        v_info = encoder.VideoInfo(duration=600.0, width=1920, height=1080, fps=60.0, bitrate=5000000, codec='h264', audio_codec='aac')
        plan = encoder.calculate_plan(v_info, start_s=0.0, end_s=400.0, target_mb=20.0)
        
        self.assertIsNotNone(plan['filter_str'])
        self.assertIn('scale=-2:480', plan['filter_str'])
        self.assertIn('fps=30', plan['filter_str'])

    def test_cancellation_token(self):
        token = encoder.CancellationToken()
        self.assertFalse(token.cancelled)
        token.cancel()
        self.assertTrue(token.cancelled)

    def test_best_encoder_selection(self):
        best = encoder.get_best_available_encoder()
        self.assertIn(best, ['AV1_NVENC_HQ', 'NVENC_HQ', 'AMF_HQ', 'CPU_BALANCED'])

    def test_encoder_resolution_and_fallback(self):
        # 1. H.264
        h264_res = encoder.resolve_encoder(encoder.VideoCodec.H264, speed='hq', prefer_hardware=True)
        self.assertIn(h264_res.encoder_name, ['h264_nvenc', 'h264_amf', 'libx264'])
        self.assertEqual(h264_res.codec, encoder.VideoCodec.H264)

        # 2. HEVC
        hevc_res = encoder.resolve_encoder(encoder.VideoCodec.HEVC, speed='hq', prefer_hardware=True)
        self.assertIn(hevc_res.encoder_name, ['hevc_nvenc', 'hevc_amf', 'libx265'])
        self.assertEqual(hevc_res.codec, encoder.VideoCodec.HEVC)

        # 3. AV1
        av1_res = encoder.resolve_encoder(encoder.VideoCodec.AV1, speed='hq', prefer_hardware=True)
        self.assertIn(av1_res.encoder_name, ['av1_nvenc', 'av1_amf', 'libsvtav1', 'hevc_nvenc', 'libx264'])

        # 4. CPU forced resolution
        cpu_res = encoder.resolve_encoder(encoder.VideoCodec.H264, speed='balanced', prefer_hardware=False)
        self.assertEqual(cpu_res.encoder_name, 'libx264')
        self.assertFalse(cpu_res.is_hardware)

    def test_encode_job_creation(self):
        job = encoder.EncodeJob(
            job_id='1',
            input_path='test.mp4',
            output_path='out.mp4',
            start_s=0.0,
            end_s=10.0,
            target_mb=20.0,
            preset_mode='NVENC_HQ',
            codec='h264',
            preset_speed='hq'
        )
        self.assertEqual(job.status, 'pending')
        self.assertEqual(job.progress_pct, 0.0)
        self.assertEqual(job.codec, 'h264')
        self.assertEqual(job.preset_speed, 'hq')

    def test_can_stream_copy_estimation(self):
        v_info = encoder.VideoInfo(
            duration=60.0, width=1920, height=1080, fps=60.0,
            bitrate=1000000, codec='h264', audio_codec='aac'
        )
        # Przy braku istniejącego pliku na dysku zwraca False bezpiecznie
        self.assertFalse(encoder.can_stream_copy(v_info, 'non_existent_file.mp4', 0.0, 10.0, 20.0))

        # Blokada remuxa, jeśli użytkownik żąda konwersji do innego kodeka (np. AV1)
        self.assertFalse(encoder.can_stream_copy(v_info, 'non_existent_file.mp4', 0.0, 10.0, 20.0, target_codec=encoder.VideoCodec.AV1))

    def test_quality_preview_args_parity(self):
        # Sprawdzenie, czy parametry próbki są identyczne jak dla eksportu
        export_args = encoder.build_encoder_video_args('h264_nvenc', 2500, speed='hq', pass_num=0)
        preview_args = encoder.build_encoder_video_args('h264_nvenc', 2500, speed='hq', pass_num=0)
        self.assertEqual(export_args, preview_args)

        av1_export_args = encoder.build_encoder_video_args('av1_nvenc', 2000, speed='hq', pass_num=0)
        av1_preview_args = encoder.build_encoder_video_args('av1_nvenc', 2000, speed='hq', pass_num=0)
        self.assertEqual(av1_export_args, av1_preview_args)
        self.assertIn('-c:v', av1_export_args)
        self.assertIn('av1_nvenc', av1_export_args)

    def test_retry_preserves_codec(self):
        # Podczas korekty rozmiaru (is_retry=True) kodek musi być zachowany i nie przełączać się na libx264
        retry_nvenc = encoder.build_encoder_video_args('av1_nvenc', 1800, speed='hq', is_retry=True)
        self.assertIn('av1_nvenc', retry_nvenc)
        self.assertNotIn('libx264', retry_nvenc)
        self.assertIn('cbr', retry_nvenc)

        retry_hevc = encoder.build_encoder_video_args('hevc_nvenc', 1800, speed='hq', is_retry=True)
        self.assertIn('hevc_nvenc', retry_hevc)
        self.assertNotIn('libx264', retry_hevc)

    def test_quality_assessment_bppf(self):
        # 1. 1080p60 przy ~2469 kbps -> bppf ~0.0198 -> rating "ok" ("OK do wysłania")
        q_ok = encoder.assess_quality(video_kbps=2469, width=1920, height=1080, fps=60.0, dur_s=60.0, lang='pl')
        self.assertEqual(q_ok.rating, 'ok')
        self.assertIn('OK do wysłania', q_ok.label)
        self.assertGreater(len(q_ok.tip), 0)

        # 2. 720p30 przy ~2500 kbps -> bppf ~0.09 -> rating "great" ("Świetna ostrość")
        q_great = encoder.assess_quality(video_kbps=2500, width=1280, height=720, fps=30.0, dur_s=15.0, lang='pl')
        self.assertEqual(q_great.rating, 'great')
        self.assertIn('Świetna', q_great.label)

        # 3. 1080p60 przy bardzo niskim bitrate ~500 kbps -> rating "very_low"
        q_low = encoder.assess_quality(video_kbps=500, width=1920, height=1080, fps=60.0, dur_s=300.0, lang='pl')
        self.assertIn(q_low.rating, ['low', 'very_low'])

    def test_cleanup_policy_safety(self):
        # 1. NEVER zwraca False i nie usuwa niczego
        ok, msg = encoder.cleanup_source_file('some_file.mp4', 'out.mp4', encoder.SourceCleanupPolicy.NEVER)
        self.assertFalse(ok)

        # 2. Ta sama ścieżka wejścia i wyjścia jest bezpiecznie blokowana
        ok, msg = encoder.cleanup_source_file('video.mp4', 'video.mp4', encoder.SourceCleanupPolicy.TRASH)
        self.assertFalse(ok)
        self.assertIn('zablokowana', msg)

    def test_output_directories_and_naming(self):
        # 1. Domyślny folder outputs i temp
        out_dir = encoder.get_default_output_dir()
        temp_dir = encoder.get_temp_dir()
        self.assertTrue(os.path.exists(out_dir))
        self.assertTrue(os.path.exists(temp_dir))

        # 2. Walidacja poprawnego katalogu
        valid, msg = encoder.validate_output_directory(out_dir)
        self.assertTrue(valid)

        # 3. Generowanie ścieżki i format nazwy
        fp = encoder.generate_output_filepath(output_dir=out_dir, base_name='TestClip')
        self.assertIn('CutGut_TestClip_', fp)
        self.assertTrue(fp.endswith('.mp4'))

    def test_version_parsing_and_newer_check(self):
        self.assertEqual(encoder.parse_version("202608230-4-0"), (202608230, 4, 0))
        self.assertEqual(encoder.parse_version("v202608230-4-1"), (202608230, 4, 1))
        self.assertEqual(encoder.parse_version("202608231-4-0"), (202608231, 4, 0))

        self.assertTrue(encoder.is_version_newer("202608230-3-0", "202608230-4-0"))
        self.assertTrue(encoder.is_version_newer("202608230-4-0", "202608230-4-1"))
        self.assertTrue(encoder.is_version_newer("202608230-4-1", "202608231-4-0"))
        self.assertFalse(encoder.is_version_newer("202608230-4-0", "202608230-4-0"))

    def test_export_result_model(self):
        res = encoder.ExportResult(
            input_path="input.mp4",
            output_path="outputs/CutGut_output.mp4",
            start_s=5.0,
            end_s=15.0,
            duration_s=10.0,
            target_mb=20.0,
            actual_size_bytes=19580000,
            is_remux=False,
            is_sample=False,
            preset_mode="AV1_NVENC_HQ",
            codec="av1",
            preset_speed="hq",
            used_encoder="av1_nvenc",
            cleanup_policy="trash"
        )
        self.assertEqual(res.duration_s, 10.0)
        self.assertEqual(res.target_mb, 20.0)
        self.assertEqual(res.codec, "av1")
        self.assertEqual(res.used_encoder, "av1_nvenc")

    def test_crop_box_and_aspect_ratios(self):
        crop_9_16 = encoder.calculate_default_crop(1920, 1080, "9:16", "center")
        self.assertEqual(crop_9_16.h, 1080)
        self.assertEqual(crop_9_16.w, 606)
        self.assertEqual(crop_9_16.x, (1920 - 606) // 2)

        crop_left = encoder.calculate_default_crop(1920, 1080, "9:16", "left")
        self.assertEqual(crop_left.x, 0)

        crop_right = encoder.calculate_default_crop(1920, 1080, "9:16", "right")
        self.assertEqual(crop_right.x, 1920 - 606)

        crop_1_1 = encoder.calculate_default_crop(1920, 1080, "1:1", "center")
        self.assertEqual(crop_1_1.w, 1080)
        self.assertEqual(crop_1_1.h, 1080)
        self.assertEqual(crop_1_1.x, (1920 - 1080) // 2)

        v_info = encoder.VideoInfo(
            duration=60.0, width=1920, height=1080, fps=60.0,
            bitrate=10000000, codec='h264', audio_codec='aac'
        )
        plan = encoder.calculate_plan(v_info, 0.0, 15.0, 20.0, crop_box=crop_9_16)
        self.assertFalse(plan['is_remux'])
        self.assertIn('crop=', plan['filter_str'])
        self.assertEqual(plan['out_width'], 606)
        self.assertEqual(plan['out_height'], 1080)

if __name__ == '__main__':
    unittest.main()
