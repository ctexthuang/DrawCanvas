const crypto = require('crypto');
function canon(v) {
  if (v === null || typeof v !== 'object') return JSON.stringify(v);
  if (Array.isArray(v)) return '[' + v.map(canon).join(',') + ']';
  return '{' + Object.keys(v).sort().map(k => JSON.stringify(k) + ':' + canon(v[k])).join(',') + '}';
}
function show(name, obj) {
  const c = canon(obj);
  const h = crypto.createHash('sha256').update(Buffer.from(c, 'utf8')).digest('hex');
  console.log('=== ' + name);
  console.log('canonical: ' + c);
  console.log('sha256: ' + h);
  console.log('inputRevision: input-v1:sha256:' + h);
  console.log('');
}
// RFC 8785 §3.2.2 sample
const rfc = {
  numbers: [333333333.33333329, 1E30, 4.50, 2e-3, 0.000000000000000000000000001],
  string: "\u20ac$\u000f\nA'B\"\\\\\"/",
  literals: [null, true, false]
};
show('RFC8785-3.2.2', rfc);

const hexA = 'a'.repeat(64), hexB = 'b'.repeat(64);
const base = {
  inputVersion: 1,
  modality: 'image',
  prompt: '一只在月光下打盹的橘猫',
  providerId: 'fixture-provider',
  adapterId: 'openai',
  modelKey: 'fixture-provider:gpt-image-2',
  remoteModelId: 'gpt-image-2',
  parameters: { size: '1024x1024' },
  media: []
};
show('V1-image-minimal', base);

const v2 = {
  inputVersion: 1,
  modality: 'image',
  prompt: '把两张参考图合成一张海报',
  providerId: 'fixture-provider',
  adapterId: 'volcengine',
  modelKey: 'fixture-provider:seedream-4-0',
  remoteModelId: 'doubao-seedream-4-0',
  parameters: { size: '2048x2048' },
  media: [
    { kind: 'image', fileName: '11111111-1111-4111-8111-111111111111.png', contentSha256: hexA },
    { kind: 'image', fileName: '22222222-2222-4222-8222-222222222222.png', contentSha256: hexB }
  ]
};
show('V2-image-refs', v2);
show('V2r-image-refs-reversed', { ...v2, media: [...v2.media].reverse() });
// JCS must preserve duplicates: the projection receives the already-prepared
// effective array; only the preparation layer may deduplicate.
show('V2d-image-refs-duplicate-preserved', { ...v2, media: [v2.media[0], v2.media[0], v2.media[1]] });

const v3 = {
  inputVersion: 1,
  modality: 'video',
  prompt: '海浪拍打礁石的慢镜头',
  providerId: 'fixture-provider',
  adapterId: 'volcengine',
  modelKey: 'fixture-provider:doubao-seedance-2-0-260128',
  remoteModelId: 'doubao-seedance-2-0-260128',
  parameters: { duration: 5, ratio: '16:9', resolution: '768P' },
  media: []
};
show('V3-video', v3);

const v4 = {
  inputVersion: 1,
  modality: 'audio',
  prompt: '欢迎回来，今天也一起画点什么吧。',
  providerId: 'fixture-provider',
  adapterId: 'minimax',
  modelKey: 'fixture-provider:speech-2.6',
  remoteModelId: 'speech-2.6',
  parameters: { emotion: '', pitch: -10, speed: 0.75, voiceId: 'female-shaonv' },
  media: []
};
show('V4-audio-minimax', v4);

// API Mart TTS sends only voice + speed; pitch/emotion are not part of its
// request. The snapshot records the normalized voice ID actually sent.
const v4b = {
  inputVersion: 1,
  modality: 'audio',
  prompt: '欢迎回来，今天也一起画点什么吧。',
  providerId: 'fixture-provider',
  adapterId: 'apimart',
  modelKey: 'fixture-provider:speech-01',
  remoteModelId: 'speech-01',
  parameters: { speed: 0.75, voiceId: 'nova' },
  media: []
};
show('V4b-audio-apimart', v4b);

const v5 = {
  inputVersion: 1,
  modality: 'image',
  prompt: '引号" 反斜杠\\ 换行\n 制表\t 控制\u0001 表情😀 组合é',
  providerId: 'fixture-provider',
  adapterId: 'openai',
  modelKey: 'fixture-provider:gpt-image-2',
  remoteModelId: 'gpt-image-2',
  parameters: { size: 'auto' },
  media: []
};
show('V5-unicode-escaping', v5);
