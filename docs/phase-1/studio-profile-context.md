# Contexto verificado no Studio

O perfil com `llama-local` e a capacidade `context_attachments` pode
informar uma chave em **Recall note by key** e selecionar uma skill no
catálogo concedido. A nota é opcional. Para anexar a skill, o perfil
abre **Review skill**, confere o texto literal, a revisão, o digest e a
geração e confirma com **Use reviewed skill**. O Studio envia a chave da
nota e a referência com geração. O servidor lê os conteúdos no
instantâneo autorizado e mede a mensagem completa antes da geração.

O recibo mostra a referência e geração da skill, seu SHA-256, a chave da
memória e o horário registrado da nota. Em outra sessão de login, o
mesmo perfil pode informar a chave do turno na mesma sessão lógica e
usar **Check turn**. A interface consulta o contexto gravado no recibo.
A geração revogada exige atualizar o catálogo e rever a seleção. Uma
mensagem acima do orçamento termina com erro de contexto na interface.

## Evidência reproduzível

Rode `cargo build --locked`, depois configure os arquivos GGUF e
llama.cpp descritos no [ensaio da fronteira](local-model-context-probe.md)
e execute com apenas loopback:

```sh
bwrap --unshare-net --die-with-parent --bind / / --dev-bind /dev /dev --proc /proc \
  python3 tests/studio_profile_context_smoke.py
```

O Chromium em 1440 × 900 e 390 × 844 revisou o texto por teclado, enviou
um turno com memória e skill, confirmou o recibo e o reabriu após nova
autenticação. Os testes recusaram a geração de concessão anterior e um
anexo acima do orçamento. Os logs do modelo registraram duas
solicitações de geração, uma para cada turno permitido. A evidência
guarda as contagens do provedor, os hashes e os viewports.

[Relatório experimental](evidence/studio-profile-context-real.json) ·
[Contrato da API](profile-inference-context-attachments.md) ·
[Checkpoint RADES](../rades/studio-profile-context-state.json)
