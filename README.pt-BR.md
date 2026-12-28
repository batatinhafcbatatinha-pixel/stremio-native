[English](README.md) | **Português (Brasil)**

# stremio-native

O app de PC do fork do Stremio, para Windows, Linux e macOS. É um programa nativo em Rust: sem navegador embutido, sem interface web e sem Node.js. A interface é [Slint](https://slint.dev), a lógica é o stremio-core, o mesmo dos outros apps, e o vídeo toca no mpv. Os torrents são baixados dentro do próprio app, então não precisa de servidor de streaming à parte.

Tem os mesmos recursos do [fork web](https://github.com/batatinhafcbatatinha-pixel/stremio-web/blob/main/README.pt-BR.md). Só legendas por IA, legendas feitas por pessoas e assistir juntos precisam do [stremio-subgen](https://github.com/batatinhafcbatatinha-pixel/stremio-subgen/blob/main/README.pt-BR.md) no PC; o resto roda no próprio app.

## Instalar

Em [Releases](https://github.com/batatinhafcbatatinha-pixel/stremio-native/releases/latest):

- **Windows (x64):** extraia o `stremio-native-windows-x64.zip` e abra o `stremio-native.exe`. O libmpv vem junto.
- **Linux (x86_64):** extraia o `stremio-native-linux-x86_64.tar.gz` e rode `./install.sh`. Ele instala em `~/.local` com um atalho no menu que também abre links `stremio://`. O vídeo precisa do libmpv do sistema: `sudo apt install libmpv2 libxkbcommon-x11-0` (Ubuntu/Debian), `sudo dnf install mpv-libs` (Fedora), `sudo pacman -S mpv` (Arch).
- **macOS (Apple Silicon, 11 ou mais novo):** extraia o `stremio-native-macos-arm64.zip` e arraste o `Stremio.app` para Aplicativos. Ele não é assinado pela Apple, então na primeira vez clique com o botão direito › Abrir (ou rode `xattr -dr com.apple.quarantine /Applications/Stremio.app`).

Pode ficar instalado junto com o Stremio oficial.

## X-Ray

Pausou, aparecem as pessoas na tela com foto, ator e personagem. O próprio app reconhece os rostos. Em animação aparecem as vozes, e a dublagem brasileira quando o áudio é dublado.

![X-Ray na pausa, no app de TV](docs/img/xray.jpg)

## Assistir juntos

Assista junto com play, pausa e posição sincronizados. A sala de cinema transforma o vídeo na tela de um cinema, com o avatar de cada um numa poltrona, no estilo da party do Xbox 360, com reações.

![Sala de cinema](docs/img/sala-de-cinema.jpg)

## Prévia na barra de tempo

Quadros sobre a barra de tempo e uma faixa de cenas quando você avança pelo teclado.

![Faixa de cenas](docs/img/faixa-de-cenas.jpg)

## Temas

Os temas do Stremio, os do fork (Cinema, AMOLED, Shinobi, Código, Vila da Folha) ou um por link. A escolha fica salva na conta.

| Cinema | AMOLED |
| --- | --- |
| ![Tema Cinema](docs/img/tema-cinema.jpg) | ![Tema AMOLED](docs/img/tema-amoled.jpg) |

## O resto

- Pular recap, abertura e créditos, pelas bases públicas ou achados pelo som dos episódios, e ir para o próximo episódio a partir dos créditos. Dá para marcar à mão no player.
- Legendas sempre no tempo, legendas feitas por pessoas, por arquivo (arrastar e soltar funciona) ou link, e legendas por IA.
- Idioma de áudio e legenda lembrado por série ou filme.
- Fontes ordenadas por Melhor combinação, e a próxima no mesmo idioma quando uma falha.
- Bandeiras em cada fonte com os idiomas do áudio, lidos do que o addon escreveu. Se ele não diz nada, vale o idioma original do título (Wikidata).
- Desligar um addon sem remover, e ver quais não responderam.
- Painel técnico, HDR direto ou convertido, velocidade de 0,25x a 3x, saltos de 1 a 30 segundos, repetição A-B, quadro a quadro e atalhos que você pode mudar.
- Anime4K (modos A, B, C e as versões rápidas), decodificação por hardware e o seu próprio `mpv.conf`.
- Miniplayer, picture-in-picture e tela cheia.
- TV ao vivo com o que está no ar e CH+/CH-.
- Descobrir com filtros, recomendações, semelhantes, mais do diretor, listas (Favoritos, Assistir novamente, Abandonei), estatísticas e biblioteca sem conta.
- `magnet:`, `stremio://`, arquivos `.torrent` e de vídeo abrem na janela que já está aberta.
- Ícone na bandeja, Discord Rich Presence, player externo (VLC) e aviso de atualização.
- Português ou inglês, conforme o sistema ou as Configurações.
- Temas de época, com luzes e desenhos (Natal, Ano-Novo e outros), que entram sozinhos na data.
- Torrents cujos seeders de agora não dão conta do arquivo saem da lista, e o que não manda quase nada por 45 segundos dá lugar ao próximo.
- A hora em que o filme termina, na página dele e no player.
- Os outros filmes da mesma franquia na página do filme.
- Nitidez, remoção de faixas de cor e shaders próprios (arquivos `.glsl` na pasta `shaders` dos dados do app).

## Arquivos

| | Dados (configurações, `mpv.conf`, log) | Cache (imagens) |
|---|---|---|
| Windows | `%APPDATA%\stremio-native` | `%LOCALAPPDATA%\stremio-native` |
| Linux | `~/.local/share/stremio-native` | `~/.cache/stremio-native` |
| macOS | `~/Library/Application Support/stremio-native` | `~/Library/Caches/stremio-native` |

Erros vão para o `stremio-native.log` na pasta de dados.

## Montar

Clone o [stremio-mobile](https://github.com/batatinhafcbatatinha-pixel/stremio-mobile) ao lado desta pasta (o `core` dele é o núcleo deste app) e rode:

    .\package.ps1             # Windows: dist\stremio-native e o zip (baixa o libmpv)
    sh packaging/package.sh   # Linux, macOS (brew install mpv dylibbundler): dist/

Bibliotecas para montar no Linux (Ubuntu): `pkg-config libssl-dev libfontconfig1-dev libxkbcommon-dev libwayland-dev`.

## Legal

Projeto não oficial, sem ligação com a Stremio ou a Smart Code. Não hospeda nem distribui conteúdo. O que você assiste vem dos addons que você instala, e o uso é responsabilidade sua. Os prints mostram filmes em domínio público.
