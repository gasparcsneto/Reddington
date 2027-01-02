# Reconstrução governada do bundle Hermes

Este lote parte do [PR #393](https://github.com/gasparcsneto/Reddington/pull/393) e da [autorização de reconstrução](https://github.com/gasparcsneto/Reddington/pull/393#issuecomment-8288124335). O procedimento produz um **candidato não aprovado** em diretório privado. O checkpoint operacional permanece em 148/150.

## Perfil da qualificação ACP de texto

O perfil `acp-text-v1` compõe o turno ACP de texto sobre o modelo local. O Hermes fixado usa um proprietário de sessões iniciado pelo cliente ACP. A cápsula seleciona explicitamente o modo upstream de sessões, fixa listas vazias de ferramentas para ACP, CLI, local e TUI, desativa o contexto de código e fornece configuração MCP vazia. O cliente aceita apenas texto e o modelo permanece acessível pelo relay local. A prova continua a exigir montagem somente leitura, scratch privado, cgroup v2 com os mesmos limites, cancelamento com saída ativa e recuperação no mesmo slot. [Cliente Hermes](https://github.com/NousResearch/hermes-agent/blob/0d1146454c1f98757ec420f14ab480c29dc8367e/hermes_cli/gateway_client.py#L345-L386) · [Resolução de ferramentas](https://github.com/NousResearch/hermes-agent/blob/0d1146454c1f98757ec420f14ab480c29dc8367e/tui_gateway/agent_factory.py#L412-L460) · [Prova operacional](../../scripts/rades/qualify-hermes-turns.py)

O perfil omite as wheels `browser-harness`, `fetch-use` e `firecrawl-anydoc`. O Hermes as aciona no escopo de navegação ou conversão de documentos. A importação de `anydoc` ocorre sob demanda na extração, e a disponibilidade da ferramenta de navegador confere `browser_harness` de forma opcional. No grafo das wheels fixadas, `browser-harness` é o único consumidor de `fetch-use`. Os dois requisitos core upstream omitidos são as raízes de navegação e documentos. [Manifesto upstream](https://github.com/NousResearch/hermes-agent/blob/0d1146454c1f98757ec420f14ab480c29dc8367e/pyproject.toml#L61-L153) · [Disponibilidade do navegador](https://github.com/NousResearch/hermes-agent/blob/0d1146454c1f98757ec420f14ab480c29dc8367e/tools/browser_use_cli.py#L258-L297) · [Carregamento de AnyDoc](https://github.com/NousResearch/hermes-agent/blob/0d1146454c1f98757ec420f14ab480c29dc8367e/tools/builtin/files/extract.py#L50-L88)

A receita verifica os METADATA e a versão de cada wheel retida, sem importar módulos do runtime candidato. O analisador PEP 508 provém da wheel pure Python de `packaging` já fixada e é usado como ferramenta de build. O perfil rejeita referências transitivas às wheels omitidas, requisitos insatisfeitos e dependências diretas sem versão verificável. A checagem inclui os extras ACP/MCP e os extras exigidos pelas dependências, no alvo Linux x86-64 com CPython 3.14.10. O lock integral continua a servir o perfil histórico `full-v1`. A evidência de cada reconstrução identifica o perfil, o SHA do manifesto e o SHA do tar.zst. A execução real permanece condicionada à triagem aplicável e à aprovação independente dos novos digests.

A reconstrução estática local produziu 40.971 arquivos, 88 wheels e 92 componentes no SBOM. Com Zstandard 1.5.7, o manifesto tem SHA-256 `31424c63af86bc418b9525b534795fcfa86a6de5f888f8c1ad786c355a2e2d79` e o tar.zst tem SHA-256 `15a6c6f409df78cd740ab1dad7dbd8ec568c1c3a66b18fb1d04da887fd4dcb2b`. Os 122 sinais coincidem por caminho, SHA-256 e categorias com a reconstrução histórica comparada. Esses totais não divulgam o inventário privado nem substituem a revisão dos achados.

## Insumos e transformações do perfil histórico

- O [lock de fontes](evidence/hermes-bundle-sources.lock.json) fixa os 95 insumos públicos do relatório de revisão, incluindo 91 wheels. O instalador PyPA 0.7.0 é um insumo de build separado e fixado por SHA-256. O wheel contém sua licença MIT. O instalador lê hashes do RECORD, instala offline e não executa código das wheels.
- A extração resolve links internos para bytes regulares e recusa entradas inesperadas, duplicadas ou fora da raiz. Preserva os bytes públicos de Hermes e CPython. A configuração do venv é gerada para `/run/rddq-bundle`. O marcador local de build, o marcador de gestão externa e a alteração anterior de `_sysconfigdata` ficam fora da receita. Os bytes de configuração da release são preservados, e as diferenças da composição anterior exigem novos digests.
- A instalação regenerou os RECORDs e conferiu os 12 scripts auxiliares de `pypng` e o manual de `qrcode` nos seus destinos. Para os scripts, a comparação inclui a troca do shebang pelo executável do venv. O [lock de avisos](evidence/hermes-rebuild-notices.lock.json) recupera os dois textos MIT de `pypng` e `firecrawl-anydoc`, as duas fichas de atribuição do GGUF e o texto Apache-2.0. A declaração Apache-2.0 do GGUF inclui atribuição a bartowski pela quantização. A ficha do modelo base fornece atribuição, com a revisão exata usada para a quantização ainda sem confirmação.
- `fetch-use 0.4.0` declara MIT, mas a wheel e o sdist não trazem aviso identificável. O repositório indicado e as atestações PyPI consultadas para a wheel e o sdist retornaram 404. O [lock público do Browser Use](https://github.com/browser-use/browser-use/blob/077c803b662ec918e2d7ebf0bb2ab6849b249224/uv.lock#L552-L559) corrobora os dois SHA-256 da distribuição. Os sete sdists publicados entre 0.1.0 e 0.4.0 foram verificados pelos digests do PyPI e não apresentaram arquivo de licença ou aviso de copyright identificado pela busca textual. O `browser-harness 0.1.13` depende de `fetch-use`. Uma composição reduzida exigiria revisão própria da cadeia de dependências e do comportamento ACP. Para `firecrawl-anydoc`, o SHA-256 também consta na [release oficial da wheel](https://github.com/firecrawl/anydoc/releases/tag/v0.2.4). A receita inclui os 73 avisos públicos dos [36 crates já identificados no ELF](evidence/hermes-firecrawl-observed-licenses.json). Confere o digest da wheel, dos archives `.crate` e de cada aviso antes de instalá-los sob `venv/share/reddington-notices/firecrawl-anydoc/native`. O ELF tem apenas a tabela de símbolos dinâmicos e a release não inclui SBOM compilado. A verificação continua parcial, com os vínculos nativos restantes e as obrigações aplicáveis ao artefato em aberto. As bibliotecas do host e a resolução do loader também dependem da qualificação do runner.

Para repetir a composição histórica em ambiente autorizado:

```sh
umask 077
base=$(mktemp -d)
python3 -B -m rades.hermes_rebuild --profile full-v1 --download --cache "$base/cache" --output "$base/first"
python3 -B -m rades.hermes_rebuild --profile full-v1 --cache "$base/cache" --output "$base/second"
cmp "$base/first/evidence.json" "$base/second/evidence.json"
```

A CI [de reconstrução](../../.github/workflows/hermes-reconstruction.yml) repete o download e a construção de `acp-text-v1` em dois runners Ubuntu hospedados. Compara perfil, manifesto, arquivo compactado, totais e versão do compressor. O download HTTPS permite até duas retentativas transitórias e mantém a validação de tamanho e digest antes de usar qualquer insumo. Somente a atestação sanitizada atravessa jobs. O manifesto integral, o tar.zst, o SBOM e os detalhes da varredura permanecem no diretório privado descartado ao encerrar o job.

Antes da inclusão dos avisos nativos, duas reconstruções locais com diretórios novos e os mesmos insumos públicos conferidos produziram exatamente **41.014 arquivos**, **899.836.211 bytes expandidos**, manifesto `c8cee8b8722e4a96ca4f77f3feb2fbd309afc9ab2a29a187ddd5a12a75c689cc` e tar.zst `138e79e53d2c7b00e6c87faff9f4e08718dc067d032bdad9b6a664a5776f1c77` com Zstandard 1.5.7. A comparação com o manifesto anterior confirmou 40.786 arquivos de bytes idênticos, 184 alterações em caminhos comuns, 44 caminhos novos e 93 retirados. O verificador de produção conferiu a árvore em montagem somente leitura. Os digests do runner podem diferir quando muda a versão do compressor. O digest de cada futura execução precisa corresponder à sua própria aprovação.

A reconstrução local com os 73 avisos nativos produziu **41.087 arquivos** e **900.150.720 bytes expandidos**, manifesto `47678ace0590d7354d01af6fafbdd97610e9de78990c5af74bec186a731967da` e tar.zst `e9fb037e471e763ffa58b98818c47ff4cb556926fcf345c9e240b607227ca3f2` com Zstandard 1.5.7. Os avisos adicionais não aumentaram os totais de sinais.

O scanner procurou cabeçalhos de chaves privadas, formatos de token e nomes sensíveis. No candidato anterior, identificou 122 arquivos distintos, 117 de componentes públicos com bytes preservados e 5 com hashes que coincidem com payloads das wheels fixadas. A coincidência com bytes públicos orienta a triagem. A revisão independente ainda precisa avaliar as ocorrências e validar os avisos. A saída pública divulga apenas os totais.

O SBOM privado histórico usa CycloneDX 1.6 e vincula os 95 insumos verificados ao manifesto e ao arquivo compactado. Registra as dependências e licenças declaradas pelas wheels com os marcadores originais. A composição é marcada como incompleta enquanto faltarem a identificação dos vínculos nativos e a confirmação das dependências do host.

## Triagem privada e vínculo da aprovação

A revisão individual conferiu todos os 122 SHA-256 contra o manifesto restrito. As categorias incluem fixtures de teste, marcadores PEM que não puderam ser interpretados como chaves, literais de documentação, sequências de exemplo, formatos incidentais dentro de um identificador e um modelo de configuração com valores numéricos. A inspeção estática não consultou serviços de autenticação. O resumo público vincula os totais aos hashes do manifesto e da lista privada de sinais. A validação operacional recusa hashes diferentes ou triagem incompleta. [Resumo](evidence/hermes-signal-triage.json)

Em executor autorizado, reconstrua `acp-text-v1` em diretório privado e execute `python3 -B -m rades.hermes_signal_triage DIRETORIO_CANDIDATO ARQUIVO_PRIVADO_NOVO`. O comando imprime somente o resumo e grava as decisões individuais localmente com permissões privadas. O revisor independente pode repetir esse procedimento com os mesmos insumos, sem transferência de inventário por GitHub Actions.

O lock mantém os bloqueios de atribuição para `fetch-use` e `firecrawl-anydoc` no perfil histórico `full-v1`. Eles não fazem parte do manifesto `acp-text-v1`. A elegibilidade estática do perfil de texto ainda exige a triagem vinculada e a revisão independente. A execução real é a prova do comportamento do perfil restrito.

## Identidade iniciadora e execução real

A integração GitHub disponível nesta sessão está autenticada como `gasparcsneto`, o mesmo usuário exigido para revisão. Use um colaborador de automação já autorizado, se houver, ou um GitHub App específico do repositório. Para o App, mantenha webhooks desativados, instale somente em `gasparcsneto/Reddington` e habilite apenas **Contents: Read and write** e a leitura implícita de metadados para criar a referência. A permissão de conteúdos é por repositório. Preserve as regras de proteção de branches e permita ao App criar somente o ref de qualificação pela política de branches adotada pelo proprietário. O token de instalação deve ser de curta duração e restrito a esse repositório. Mantenha a chave do App no mecanismo privado aprovado pelo proprietário. Nenhuma permissão de administração de Environments, Actions ou segredos é necessária para iniciar a execução. [Criação de referência](https://docs.github.com/en/rest/git/refs#create-a-reference) · [Tokens de instalação](https://docs.github.com/en/apps/creating-github-apps/authenticating-with-a-github-app/generating-an-installation-access-token-for-a-github-app)

1. Depois da CI e da comparação no SHA exato, o iniciador independente cria `refs/heads/test/rades-hermes-qualification` apontando para esse commit já existente. Use `POST /repos/gasparcsneto/Reddington/git/refs` com `ref` e `sha` exatos. A publicação do ref inicia o job de medição. Confirme em Actions que tanto `actor` quanto `triggering_actor` são distintos de `gasparcsneto`.
2. No Environment `rades-hermes-approved`, o proprietário revisa os avisos, a triagem e os dois digests do job de medição. O log de medição imprime o comentário exato para a aprovação no GitHub, com perfil, SHA, run, tentativa, manifesto e archive. A autorização depende da entrada efetivamente registrada pelo revisor obrigatório. [Revisão de deployments](https://docs.github.com/en/actions/managing-workflow-runs-and-deployments/managing-deployments/reviewing-deployments)
3. O job de qualificação reconstrói os mesmos bytes em privado, verifica a aprovação e chama `scripts/rades/qualify-hosted-hermes.sh`. O procedimento conserva montagem somente leitura, scratch isolado e cgroup v2 com 1 CPU, 2 GiB, zero swap e 64 PIDs. O turno real, cancelamento com geração ativa, encerramento da árvore, recuperação no mesmo slot e limpeza só contam a partir da evidência desse job.


## Correção de pré-requisitos do runner hospedado

A [tentativa operacional 1](https://github.com/gasparcsneto/Reddington/actions/runs/53216778084)
entregou privadamente o bundle e validou a revisão independente dos dois digests.
O job falhou antes do primeiro diagnóstico do manifesto no Ubuntu 24.04. A limpeza
do bundle e da unidade terminou com sucesso. Essa tentativa preserva o gate real
em aberto.

A [sondagem posterior no Ubuntu 24.04](https://github.com/gasparcsneto/Reddington/actions/runs/53218754792)
confirmou que Bubblewrap não vinha instalado. A instalação do pacote oficial
`0.9.0-1ubuntu0.3` foi bem-sucedida, mas a cápsula sem privilégios falhou ao
configurar o loopback no namespace isolado. Nenhuma política de namespace,
AppArmor ou capacidades foi relaxada.

O novo candidato usa Ubuntu 26.04 para as duas réplicas e para a entrega
privada. A CI executa uma cápsula de teste com os argumentos do runtime e
verifica a delegação efetiva, os limites e a limpeza com um processo sintético,
sem credenciais ou bundle. O job protegido repete a verificação do Bubblewrap.
A comparação no SHA novo mede novamente os digests e a versão do compactador.
A qualificação real requer aprovação independente vinculada ao SHA e aos digests
da nova tentativa.


## Montagem canônica antes do turno Hermes

No [segundo ensaio protegido](https://github.com/gasparcsneto/Reddington/actions/runs/53224576980),
a entrega, a aprovação independente, o manifesto e a limpeza passaram. O
operador recusou o ambiente Python porque `pyvenv.cfg` aponta para o prefixo
reproduzível `/run/rddq-bundle/python/bin`, mas a unidade usou o diretório
temporário de entrega como caminho de runtime. Nenhum turno foi executado.

A unidade passa a montar o mesmo bundle somente para leitura em
`/run/rddq-bundle`. A montagem é confinada à unidade. O inventário, os hashes,
o prefixo do Python, os limites e as verificações do operador permanecem
obrigatórios. Cada réplica confere o bundle montado com `--verify-only`. Este
modo só executa o verificador do repositório e não executa o Python, o modelo ou
o código contidos no bundle. O ensaio de turno continua sujeito à aprovação
independente do SHA e dos digests da tentativa.
