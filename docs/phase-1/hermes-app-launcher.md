# Iniciador independente do Hermes no GitHub Actions

O lançador usa a instalação privada `200323986` do App `reddington-rades-hermes-qualifier` (`6500354`), restrita a `gasparcsneto/Reddington`. O candidato ACP permanece em `f565d6dc575c9c11a4b0b2439eb1ea91f6b3a8f1`. A única publicação feita com a credencial do App cria `refs/heads/test/rades-hermes-qualification` no SHA desse candidato. [Autorização de custódia](https://github.com/gasparcsneto/Reddington/pull/452#issuecomment-8291917925)

As instruções de criação e os SHAs nesta primeira parte registram o procedimento
da tentativa inicial. A seção final fixa os SHAs e os controles da tentativa
sucessora.

## Publicação inicial e verificação sem credencial

1. O push de desenvolvimento em `docs/rades-hermes-app-launcher` executa somente o preflight público do [workflow](../../.github/workflows/hermes-app-launcher.yml). Confira a comparação de reconstrução e a CI do candidato ACP, a CI Phase 0 do SHA exato do lançador e o preflight nesse mesmo SHA. O preflight verifica o checkout e a identidade do iniciador, além do ruleset ativo `31059138` e dos dois Environments. [Infraestrutura confirmada](https://github.com/gasparcsneto/Reddington/pull/452#issuecomment-8291967458)
2. Após revisão e CI, publique o SHA exato do lançador pelo proprietário no ref `refs/heads/ops/rades-hermes-launcher`. O ruleset restringe criação, atualização, exclusão e force push de `main`, `consolidate/v0.1-editor` e do ref operacional do lançador. A única exceção verificada é o administrador do repositório. O App tem permissão por repositório e não integra essa exceção. A API do GitHub restringe a lista de bypass a quem pode escrever no ruleset. O runner exige uma atestação administrativa autenticada com a lista integral e compara o restante do estado atual, incluindo revisões e regras efetivas. Uma resposta que omite a lista, sozinha, mantém o workflow bloqueado. [API de rulesets](https://docs.github.com/en/rest/repos/rules#get-a-repository-ruleset) Use `Re-run all jobs` em caso de falha anterior à criação do ref Hermes, depois de verificar a causa e a revogação. [Ruleset](https://github.com/gasparcsneto/Reddington/settings/rules/31059138)

## Atestação administrativa vinculada ao run

O preflight do workflow espera uma atestação autenticada por até quatro minutos. Em uma sessão administrativa GitHub no Cloud, confira o checkout do lançador e execute `python3 -B -m rades.hermes_app_launcher --administrative-attestation RUN_ID`. Esse comando lê a lista integral pela API com a identidade administrativa existente, verifica as regras e os dois Environments e imprime apenas metadados de política. A execução em GitHub Actions não tem acesso ao modo de emissão da atestação.

Publique o texto emitido como um comentário novo no PR #452, usando a identidade administrativa autenticada `gasparcsneto`. O runner confere o autor e o ID numérico no GitHub, a associação `OWNER`, o horário GitHub, a ausência de edição, o SHA, o ref, o run e a tentativa. O registro contém o ruleset 31059138 com sua revisão, escopo, regras e lista completa de bypass, além dos IDs e revisões dos dois Environments. O runner recusa divergência nas propriedades observáveis, nos revisores, nas regras efetivas ou na lista fornecida. Cada registro vale por quinze minutos e só serve para o run e tentativa a que foi vinculado. Publique uma nova atestação quando a anterior expirar. [Autorização da fonte administrativa](https://github.com/gasparcsneto/Reddington/pull/452#issuecomment-8292756160)

A atestação é uma verificação administrativa da política. O proprietário continua a autorizar a custódia da chave no Environment de lançamento e a aprovar de forma independente os digests no run separado da qualificação Hermes.

## Custódia e disparo protegidos

1. Em **Settings → Environments → rades-hermes-app-launcher**, grave o SHA completo validado na variável de Environment `RADES_HERMES_LAUNCHER_APPROVED_SHA`. Confirme a branch exclusiva `ops/rades-hermes-launcher`, o revisor `gasparcsneto` e o bypass administrativo desativado. O proprietário pode iniciar e autorizar esse Environment de custódia. O Environment de qualificação continua separado e exige revisão independente. [Environment do lançador](https://github.com/gasparcsneto/Reddington/settings/environments/32907881148/edit)
2. Gere uma chave privada dedicada do App somente depois da verificação da configuração e do SHA. Use um navegador no Cloud e coloque o PEM diretamente em **Environment secrets** com nome `RADES_HERMES_APP_PRIVATE_KEY`. A chave se aplica apenas ao Environment do lançador. Exclua a cópia transitória do executor usado para cadastrar o segredo. [Geração de chave](https://docs.github.com/en/apps/creating-github-apps/authenticating-with-a-github-app/managing-private-keys-for-github-apps)
3. No run do lançador, autorize a execução aguardando `rades-hermes-app-launcher`. O job verifica o SHA aprovado antes do passo que recebe o secret. O processo retira a chave do ambiente, materializa o arquivo em tmpfs com diretório `0700` e arquivo `0600` e remove a cópia logo após assinar o JWT. A configuração e o código revisado limitam o acesso ao secret ao job e ao ref autorizados.
4. O lançador confere App, instalação e permissões e emite um token de instalação restrito ao ID `1495832542`, com `contents: write` e leitura implícita de metadados. Uma guarda Git aceita a criação única do ref fixo no SHA do candidato. O bloco `finally` revoga o token após a tentativa. Uma negativa de `Workflows: write` bloqueia a operação para revisão, sem aumento automático do escopo. Em perda de executor ou revogação não confirmada, encerre o uso e aguarde a expiração GitHub de até uma hora antes de retomar. [Tokens de instalação](https://docs.github.com/en/apps/creating-github-apps/authenticating-with-a-github-app/generating-an-installation-access-token-for-a-github-app) · [Revogação](https://docs.github.com/en/rest/apps/installations#revoke-an-installation-access-token)
5. Após a criação do run, remova o secret do Environment e revogue no App a chave dedicada ao ensaio. O workflow de qualificação iniciado tem suas próprias credenciais. Para outro lançamento autorizado, use nova chave e verifique novamente as políticas, refs e SHAs.

## Revisão independente e prova real

O lançador exige `actor` e `triggering_actor` iguais a `reddington-rades-hermes-qualifier[bot]` no run criado. O lançador registra a aceitação do push e a revogação do token antes de consultar o ref e o run com tentativas de leitura limitadas. Se a API ainda não exibir o ref ou o run, `python3 -B -m rades.hermes_app_launcher --inspect-run` recupera a evidência sem chave ou novo push. Um SHA divergente ou múltiplos runs continuam bloqueando a confirmação.

O job de medição do run de qualificação emite a frase exata para a aprovação de `gasparcsneto` em `rades-hermes-approved`. A frase vincula SHA, run, tentativa, perfil e os dois digests. Depois da aprovação autenticada, a qualificação reconstitui privadamente e verifica o candidato para realizar o turno real, com scratch isolado, bundle somente leitura, 1 CPU, 2 GiB, zero swap e 64 PIDs. A prova também cobre cancelamento durante a geração, encerramento da árvore, recuperação no mesmo slot e limpeza. [Workflow de qualificação aprovado pela CI](https://github.com/gasparcsneto/Reddington/blob/f565d6dc575c9c11a4b0b2439eb1ea91f6b3a8f1/.github/workflows/hermes-qualification.yml)


## Lançamento do sucessor deste ensaio

O candidato `323a8e60139cd2e90086f150ae2f8b9473bcb278` é o SHA exato do
[PR #454](https://github.com/gasparcsneto/Reddington/pull/454). O lançador
confere o ref no predecessor `f565d6dc575c9c11a4b0b2439eb1ea91f6b3a8f1` e
exige que o [run anterior](https://github.com/gasparcsneto/Reddington/actions/runs/53216778084)
tenha falhado após a aprovação independente e concluído a limpeza. A guarda
local exige ancestralidade, o predecessor exato e um único fast-forward para o
sucessor. A revogação do token vem antes da confirmação por leitura do SHA novo.
O ref e o histórico anterior são preservados. A consulta ao run anterior
usa o token efêmero do workflow com `actions: read`. As permissões do GitHub
App permanecem em Contents e Metadata.

O lançamento depende da revisão deste novo SHA protegido e da autorização
operacional do proprietário. A chave anterior não é reutilizada. O run seguinte
emite sua própria aprovação independente vinculada ao SHA, à tentativa e aos
digests reconstruídos.


## Tentativa após a correção da montagem

O [segundo ensaio](https://github.com/gasparcsneto/Reddington/actions/runs/53224576980)
validou a entrega privada e a aprovação independente. O preflight do operador
detectou o caminho de runtime incorreto e o job limpou os recursos. O novo
sucessor é `973ad4008b163efb6624846060e364ef112cfbaa`, do
[PR #456](https://github.com/gasparcsneto/Reddington/pull/456). O lançador só
aceita um fast-forward a partir de
`323a8e60139cd2e90086f150ae2f8b9473bcb278` depois de verificar o run anterior e
a limpeza. A configuração protegida deve ser autorizada para este SHA. O App
usa uma nova chave dedicada e o ensaio exige revisão independente própria.
