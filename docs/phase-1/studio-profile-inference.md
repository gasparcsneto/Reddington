# Inferência local por perfil no Studio

Um perfil com concessão para o modelo local pode selecionar
`llama-local` em **Local agent**. Nesse modo, o Studio usa a rota de
turnos autenticados. A ação **Send turn** cria uma chave para a sessão
lógica escolhida. O resultado chega em partes e o Studio assinala a
confirmação depois que a ponte gravou o resultado no SQLite.

**Cancel prompt** interrompe o stream e limpa a saída provisória. A
ação **Check turn** consulta o estado do mesmo turno. Para recuperar um
resultado após entrar novamente, use o mesmo perfil, sessão lógica e
chave. Os contadores aparecem quando o provedor os informou.
O modo de perfil usa prompts de texto simples. Os controles de memória,
skill e ferramentas ficam disponíveis no modo determinístico.

## Evidência reproduzível

Execute `cargo build --locked` e disponibilize o arquivo compactado
llama.cpp b7966 e o GGUF fixado da Continuidade 006. O teste confere os
SHA-256 antes de extrair e executar o binário. Ele inicia a inferência
em CPU, com uma thread, contexto 768, um slot e sem GPU.

```sh
export REDDINGTON_TEST_LLAMA_ARCHIVE=/caminho/llama.tar.gz
export REDDINGTON_TEST_GGUF=/caminho/model.gguf
bwrap --unshare-net --die-with-parent --bind / / --dev-bind /dev /dev --proc /proc \
  python3 tests/studio_profile_inference_smoke.py
```

No Chromium em 1440 × 900 e 390 × 844, o perfil habilitado recebeu texto
antes de cancelar, consultou o cancelamento, concluiu outro prompt e
recuperou a primeira resposta depois de entrar novamente. Um perfil
diferente teve a consulta recusada e recebeu somente o provedor
determinístico. A execução usou apenas a interface `lo`. O relatório
registra os contadores do provedor por viewport e o contexto configurado.
A medição do contexto efetivo com o template de chat fica para o próximo lote.

[Relatório experimental](evidence/studio-profile-inference-real.json) ·
[Rota autenticada](profile-inference-bridge.md) ·
[Checkpoint RADES](../rades/studio-profile-inference-state.json)
