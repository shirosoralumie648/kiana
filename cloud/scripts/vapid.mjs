// Pipe the secret directly to a trusted secret store. Do not print it
// in an interactive terminal, include it in argv or write a project file.
import {webcrypto} from 'node:crypto';

if(process.stdout.isTTY){
  console.error('请将输出直接传给密钥管理器。配置方法见 cloud/README.md。');
  process.exitCode=2;
}else{
  const keys=await webcrypto.subtle.generateKey({name:'ECDSA',namedCurve:'P-256'},true,['sign','verify']);
  process.stdout.write(JSON.stringify(await webcrypto.subtle.exportKey('jwk',keys.privateKey)));
}
