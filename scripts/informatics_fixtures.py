"""Build invented Informatics JSON API fixtures without network access."""
import html
import json
from pathlib import Path

from boj_fixtures import toml

ROOT = Path(__file__).resolve().parents[1] / 'tests/fixtures/sites/informatics'
URL = 'https://informatics.msk.ru/mod/statements/view.php?chapterid=1'
API = 'https://informatics.msk.ru/py/problem/1/json'


def pairs(count=2):
    return [(f'{20+i} {40+i}\n', f'{60+2*i}\n') for i in range(count)]


def samples_html(samples):
    return ''.join('<div class="sample-test">' + ''.join(
        f'<div class="{side}"><pre class="content">{html.escape(text)}</pre></div>'
        for side, text in zip(('input', 'output'), pair)) + '</div>' for pair in samples)


def problem():
    return dict(id=1, name='  Synthetic   Сумма  ', content='<p>Сложите два числа.</p>',
                sample_tests_html=samples_html(pairs()), timelimit=1.5,
                memorylimit=64 << 20, output_only=False, languages=['cpp'])


def case(name, body=None, *, samples=None, time=1500, memory=64 << 20,
         title='Synthetic Сумма', kind='batch', warnings=(), failure=None,
         reason='', status=200, headers=None, input_url=URL):
    path = ROOT / name
    path.mkdir(parents=True, exist_ok=True)
    samples = pairs() if samples is None else samples
    assert len(samples) == len(set(samples)), 'sample pairs must be distinct'
    expected = dict(identity='informatics:1', url=URL, kind=kind,
                    limits={k: v for k, v in [('time_ms', time), ('memory_bytes', memory)] if v is not None},
                    availability=dict(title=title is not None, kind=True, time_ms=time is not None, memory_bytes=memory is not None),
                    warnings=list(warnings), samples=[dict(input=a, answer=b) for a, b in samples])
    if title is not None:
        expected['title'] = title
    if failure:
        expected = dict(failure=failure, reason=reason)
    body = problem() if body is None else body
    if isinstance(body, dict):
        body = json.dumps(body, ensure_ascii=False)
    path.joinpath('body-0.json').write_text(body, encoding='utf-8', newline='\n')
    record = f'adapter = "informatics"\ninput = {toml(input_url)}\nselection = "problem"\nexpect = {toml(expected)}\n'
    exchange = dict(url=API, conditional=False, status=status,
                    headers=headers if headers is not None else [['Content-Type', 'application/json; charset=utf-8']],
                    body='body-0.json', body_encoding='identity')
    record += '\n[[exchange]]\n' + ''.join(f'{k} = {toml(v)}\n' for k, v in exchange.items())
    path.joinpath('case.toml').write_text(record, encoding='utf-8', newline='\n')


def main():
    case('ordinary')
    case('view3-extra-id', input_url='http://informatics.msk.ru/mod/statements/view3.php?id=99&chapterid=1&id=88#sample')
    data = problem(); del data['timelimit']; del data['memorylimit']
    case('no-limits', data, time=None, memory=None)
    for key, field in [('timelimit', 'time_ms'), ('memorylimit', 'memory_bytes')]:
        for name, value in [('negative', -1), ('string', '1.5'), ('zero', 0), ('null', None), ('fractional', 1.2345), ('overflow', 1e30)]:
            data = problem(); data[key] = value
            case(f'{key}-{name}', data, **{('time' if key == 'timelimit' else 'memory'): None}, warnings=[f'limits_unparsed{{{field}}}'])
        data = problem(); del data[key]
        case(f'absent-{key}', data, **{('time' if key == 'timelimit' else 'memory'): None})
    data = problem(); data['timelimit'] = 1.001
    case('float-error-time', data, time=1001)
    data = problem(); data['timelimit'] = 0.0005
    case('sub-ms-time', data, time=None, warnings=['limits_unparsed{time_ms}'])
    for name in ['empty-samples', 'missing-samples', 'output-only']:
        data = problem(); data['sample_tests_html'] = ''
        if name == 'missing-samples': del data['sample_tests_html']
        if name == 'output-only': data['output_only'] = True
        case(name, data, samples=[], kind='output_only' if name == 'output-only' else 'batch',
             warnings=[] if name == 'output-only' else ['no_samples'])
    for name, text, title in [('title-empty', '   ', None), ('title-1024', 'я'*512, 'я'*512), ('title-long', 'я'*513, None)]:
        data = problem(); data['name'] = text
        case(name, data, title=title, warnings=[] if title else ['title_unparsed'])
    for name, markup in [
        ('missing-output', '<div class="input"><pre class="content">1</pre></div>'),
        ('missing-input', '<div class="output"><pre class="content">2</pre></div>'),
        ('missing-pre', '<div class="input"></div><div class="output"><pre class="content">2</pre></div>'),
        ('duplicate-output', '<div class="input"><pre class="content">1</pre></div>' + '<div class="output"><pre class="content">2</pre></div>'*2),
        ('duplicate-pre', '<div class="input"><pre class="content">1</pre><pre class="content">3</pre></div><div class="output"><pre class="content">2</pre></div>'),
    ]:
        data = problem(); data['sample_tests_html'] = '<div class="sample-test">' + markup + '</div>'
        case(name, data, failure='parser_failure', reason='pairing')
    for count in (64, 65):
        data = problem(); data['sample_tests_html'] = samples_html(pairs(count))
        case(f'samples-{count}', data, samples=pairs(count), **(dict(failure='parser_failure', reason='too_many_samples') if count == 65 else {}))
    data = problem(); data['sample_tests_html'] = ('<div class="sample-test"><div class="input"><pre class="content">\n &lt;\u00a0&amp;\r\nline<br>end\r</pre></div>'
        '<div class="output"><pre class="content"></pre></div></div>')
    case('canonical-bytes', data, samples=[(' < &\nline\nend\n', '')])
    data = problem(); data['content'] = '<p>absolute or relative error; print any valid answer</p>'
    case('english-hints', data, warnings=['tolerance_hint', 'multiple_answers_hint'])
    data = problem(); data['id'] = 2
    case('id-mismatch', data, failure='unrecognized', reason='markers')
    case('non-json', '<p>Not a statement</p>', failure='unrecognized', reason='markers')
    case('error-object', {'error': 'synthetic unknown id'}, failure='not_found')
    case('http-404', '{}', status=404, failure='not_found')
    case('login-redirect', '', status=302, headers=[['Location', '/login/index.php']], failure='auth_required')
    case('moodle-redirect', '', status=302, headers=[['Location', URL]], failure='unrecognized', reason='redirect')
    case('other-id-redirect', '', status=302, headers=[['Location', '/py/problem/2/json']], failure='unrecognized', reason='redirect')
    case('challenge', '<title>Just a moment...</title>', failure='challenge')


if __name__ == '__main__':
    main()
