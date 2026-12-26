import test from 'node:test';
import assert from 'node:assert/strict';
import {
  checkMetadataQuality,
  filterQualityResults,
  filterUpgradeResults,
  isMultiEpisodePack,
  titleMatchesMovieYear,
  titleMatchesShow,
  torrentTitleBlocked,
} from '../electron/services/search';
import {
  movieGuessFromTorrentName,
  parseEpisodeTag,
  pickMovieHit,
  showGuessFromTorrentName,
} from '../electron/services/manual-torrent';

test('titleMatchesShow enforces whole-word matching for numbered/short shows (9-1-1)', () => {
  assert.equal(titleMatchesShow('9-1-1.S10E01.1080p.WEB.h264', '9-1-1'), true);
  assert.equal(titleMatchesShow('911.S10E01.1080p.WEB.h264', '9-1-1'), true);
  assert.equal(titleMatchesShow('South.Park.1997.S10E01.2160p.WEB-DL', '9-1-1'), false);
});

test('torrentTitleBlocked matches phrases and tokens case-insensitively', () => {
  assert.equal(torrentTitleBlocked('Movie.2026.CAM.x264', 'cam, telesync'), true);
  assert.equal(torrentTitleBlocked('Movie.2026.1080p.BluRay', 'cam, telesync'), false);
});

test('manual torrent movie guessing respects year so The Odyssey (2026) never picks 1954', () => {
  const guess = movieGuessFromTorrentName('The.Odyssey.(2026).1080p.WEB-DL.x264');
  assert.equal(guess.title, 'The Odyssey');
  assert.equal(guess.year, 2026);

  const hit = pickMovieHit(
    [{ id: 47630, title: 'The Odyssey', releaseYear: 1954 }],
    guess.title,
    guess.year
  );
  assert.equal(hit, null);

  const exactHit = pickMovieHit(
    [
      { id: 47630, title: 'The Odyssey', releaseYear: 1954 },
      { id: 33764258, title: 'The Odyssey', releaseYear: 2026 },
    ],
    guess.title,
    guess.year
  );
  assert.equal(exactHit?.id, 33764258);
});

test('parseEpisodeTag handles SxxExx and NxNN formats', () => {
  assert.deepEqual(parseEpisodeTag('Show.S02E05.1080p.mkv'), { season: 2, episode: 5 });
  assert.deepEqual(parseEpisodeTag('Show.2x05.720p.mkv'), { season: 2, episode: 5 });
  assert.equal(parseEpisodeTag('The.Matrix.1999.1080p.BluRay.mkv'), null);
});

test('titleMatchesMovieYear allows year-titled movies like Blade Runner 2049 (2017) and 1917 (2019)', () => {
  assert.equal(
    titleMatchesMovieYear('Blade.Runner.2049.2017.1080p.BluRay', 2017, 'Blade Runner 2049'),
    true
  );
  assert.equal(
    titleMatchesMovieYear('Blade.Runner.1982.1080p.BluRay', 2017, 'Blade Runner 2049'),
    false
  );
  assert.equal(
    titleMatchesMovieYear('1917.2019.2160p.UHD.BluRay', 2019, '1917'),
    true
  );
  assert.equal(
    titleMatchesMovieYear('The.Odyssey.1954.1080p.BluRay', 2026, 'The Odyssey'),
    false
  );
});

test('isMultiEpisodePack does not false-match single episode titles containing to 1080p', () => {
  assert.equal(isMultiEpisodePack('Show.S01E01-E03.1080p.WEB-DL'), true);
  assert.equal(isMultiEpisodePack('Show.S01E01.to.S01E04.1080p.WEB-DL'), true);
  assert.equal(isMultiEpisodePack('Show.S01E05.to.1080p.WEB-DL'), false);
  assert.equal(isMultiEpisodePack('Show.S01E05.Back.to.1080p.WEB-DL'), false);
});

test('filterQualityResults and filterUpgradeResults reject junk releases (CAM/TS/Sample)', () => {
  const cam = {
    title: 'New.Movie.2026.1080p.HDCAM.x264',
    magnet: 'magnet:?xt=urn:btih:1111111111111111111111111111111111111111',
    size: 2 * 1024 * 1024 * 1024,
    seeders: 50,
    leechers: 10,
    source: 'apibay',
    resolution: '1080p' as const,
  };
  const clean = {
    ...cam,
    title: 'New.Movie.2026.1080p.BluRay.x264',
  };
  assert.equal(filterQualityResults([cam, clean], '1080p', 'movie').length, 1);
  assert.equal(filterUpgradeResults([cam, clean], '1080p', 'movie').length, 1);
});

test('manual torrent guessing handles show episode titles and year-titled movies', () => {
  assert.equal(
    showGuessFromTorrentName('Breaking.Bad.S01E01.Pilot.1080p.BluRay.x264'),
    'Breaking Bad'
  );
  assert.equal(
    showGuessFromTorrentName('The.Bear.2x07.Forks.1080p.WEB-DL'),
    'The Bear'
  );
  assert.deepEqual(
    movieGuessFromTorrentName('Blade.Runner.2049.(2017).1080p.BluRay'),
    { title: 'Blade Runner 2049', year: 2017 }
  );
  assert.deepEqual(
    movieGuessFromTorrentName('Blade.Runner.2049.2017.1080p.BluRay'),
    { title: 'Blade Runner 2049', year: 2017 }
  );
});

test('checkMetadataQuality rejects undersized and below-minimum torrents at 0% metadata', () => {
  const MB = 1024 * 1024;
  const rules = {
    preferred: '1080p' as const,
    minimum: '720p' as const,
    minSizeMb: { '720p': 1500, '1080p': 4000, '2160p': 8000 },
  };

  // Exact scenario from log: YTS 1080p at 1941 MB vs 4000 MB minimum
  const small1080 = checkMetadataQuality(
    'Bad.Day.2026.1080p.WEBRip.x264-YTS.mp4',
    1941 * MB,
    'Bad Day (2026) [1080p] [WEBRip] [5.1] [YTS.GG]',
    rules
  );
  assert.equal(small1080.ok, false);
  if (!small1080.ok) assert.match(small1080.reason, /1941 MB < 4000 MB/);

  // Valid 1080p above minimum passes
  assert.deepEqual(
    checkMetadataQuality('Bad.Day.2026.1080p.WEB-DL.mkv', 4500 * MB, 'Bad Day 2026 1080p', rules),
    { ok: true }
  );

  // Below minimum resolution (720p when minimum is 1080p) is rejected immediately
  const strict1080 = { ...rules, minimum: '1080p' as const };
  const tooLowRes = checkMetadataQuality(
    'Bad.Day.2026.720p.WEBRip.mp4',
    2500 * MB,
    'Bad Day 2026 720p',
    strict1080
  );
  assert.equal(tooLowRes.ok, false);

  // Unlabeled file smaller than lowest allowed resolution floor (900 MB < 1500 MB) is rejected
  const unlabeledTiny = checkMetadataQuality('Bad.Day.2026.mkv', 900 * MB, 'Bad Day 2026', rules);
  assert.equal(unlabeledTiny.ok, false);

  // Unlabeled file between 720p floor (1500 MB) and 1080p floor (4000 MB) waits for ffprobe
  assert.deepEqual(
    checkMetadataQuality('Bad.Day.2026.mkv', 2000 * MB, 'Bad Day 2026', rules),
    { ok: true }
  );

  // Manual pick with ignoreMinSize (all minSizeMb = 0) passes regardless of size
  const manualRules = {
    preferred: '1080p' as const,
    minimum: '720p' as const,
    minSizeMb: { '720p': 0, '1080p': 0, '2160p': 0 },
  };
  assert.deepEqual(
    checkMetadataQuality('Bad.Day.2026.1080p.YTS.mp4', 1760 * MB, 'Bad Day 2026 1080p', manualRules),
    { ok: true }
  );
});
