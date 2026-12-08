// OCIO owns config parsing, view transforms and floating-point image processing.
#include <OpenColorIO/OpenColorIO.h>
#include <algorithm>
#include <future>
#include <thread>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <iostream>
#include <stdexcept>
#include <string>
#include <vector>
#ifdef _WIN32
#include <fcntl.h>
#include <io.h>
#endif
namespace ocio = OCIO_NAMESPACE;

static std::string quoted(const char *text) {
    std::string result = "\"";
    for (const unsigned char c : std::string(text ? text : "")) {
        if (c == '"' || c == '\\') result += '\\';
        if (c < 32) {
            char escaped[7];
            std::snprintf(escaped, sizeof escaped, "\\u%04x", c);
            result += escaped;
        } else result += c;
    }
    return result + "\"";
}

static void catalog(const ocio::ConstConfigRcPtr &config, const char *path) {
    std::cout << "{\"spaces\":[";
    for (int i = 0; i < config->getNumColorSpaces(); ++i)
        std::cout << (i ? "," : "") << quoted(config->getColorSpaceNameByIndex(i));
    std::cout << "],\"encodings\":{";
    for (int i = 0; i < config->getNumColorSpaces(); ++i) {
        const auto name = config->getColorSpaceNameByIndex(i);
        std::cout << (i ? "," : "") << quoted(name) << ":" << quoted(config->getColorSpace(name)->getEncoding());
    }
    std::cout << "},\"aliases\":{";
    bool first = true;
    const auto alias = [&](const char *name, const char *canonical) {
        std::cout << (first ? "" : ",") << quoted(name) << ":" << quoted(canonical);
        first = false;
    };
    for (int i = 0; i < config->getNumColorSpaces(ocio::SEARCH_REFERENCE_SPACE_ALL, ocio::COLORSPACE_ALL); ++i) {
        const auto name = config->getColorSpaceNameByIndex(ocio::SEARCH_REFERENCE_SPACE_ALL, ocio::COLORSPACE_ALL, i);
        const auto space = config->getColorSpace(name);
        alias(name, name);
        for (size_t j = 0; j < space->getNumAliases(); ++j) alias(space->getAlias(j), name);
    }
    std::cout << "},\"roles\":{";
    for (int i = 0; i < config->getNumRoles(); ++i)
        std::cout << (i ? "," : "") << quoted(config->getRoleName(i)) << ":" << quoted(config->getRoleColorSpace(i));
    std::cout << "},\"displays\":[";
    for (int i = 0; i < config->getNumDisplays(); ++i) {
        const auto display = config->getDisplay(i);
        std::cout << (i ? "," : "") << "{\"name\":" << quoted(display) << ",\"views\":[";
        for (int j = 0; j < config->getNumViews(display); ++j)
            std::cout << (j ? "," : "") << quoted(config->getView(display, j));
        std::cout << "]}";
    }
    const auto display = config->getDefaultDisplay();
    const auto linear = config->getColorSpace("scene_linear");
    std::cout << "],\"default_display\":" << quoted(display)
              << ",\"default_view\":" << quoted(config->getDefaultView(display))
              << ",\"scene_linear\":" << quoted(linear ? linear->getName() : "");
    if (path && !config->filepathOnlyMatchesDefaultRule(path)) {
        size_t matched = 0, generic = 0;
        const auto result = config->getColorSpaceFromFilepath(path, matched);
        const std::string file(path);
        const auto dot = file.find_last_of('.');
        const auto separator = file.find_last_of("/\\");
        const auto extension = dot != std::string::npos && (separator == std::string::npos || dot > separator)
            ? file.substr(dot) : "";
        // Ask OCIO which rule a neutral basename and path match for the same
        // extension. This also handles regex-based extension rules in .ocioz.
        config->getColorSpaceFromFilepath(("__rr_untagged__" + extension).c_str(), generic);
        std::cout << ",\"file_rule\":" << quoted(result)
                  << ",\"file_rule_name\":" << quoted(config->getFileRules()->getName(matched))
                  << ",\"specific_file_rule\":" << (matched != generic ? "true" : "false");
    }
    std::cout << "}\n";
}

static ocio::ConstCPUProcessorRcPtr processor(const ocio::ConstConfigRcPtr &config,
                                              const char *source, const char *display,
                                              const char *view, const char *target) {
    const auto space = config->getColorSpace(source);
    if (!space) throw std::runtime_error(std::string("Unknown input color space: ") + source);
    if (*target) return config->getProcessor(source, target)->getDefaultCPUProcessor();

    // A mastered movie already carries a viewing transform. Invert that view
    // before applying a different rendering to avoid a second tone mapping.
    if (space->getReferenceSpaceType() == ocio::REFERENCE_SPACE_DISPLAY) {
        for (int i = 0; i < config->getNumDisplays(); ++i) {
            const char *incoming = config->getDisplay(i);
            if (std::strcmp(incoming, space->getName()) != 0) continue;
            const auto first = config->getDefaultView(incoming);
            if (std::strcmp(incoming, display) == 0 && std::strcmp(first, view) == 0)
                return config->getProcessor(source, source)->getDefaultCPUProcessor();
            const auto scene = config->getColorSpace("scene_linear");
            if (!scene) break;
            auto group = ocio::GroupTransform::Create();
            group->appendTransform(config->getProcessor(scene->getName(), incoming, first,
                ocio::TRANSFORM_DIR_INVERSE)->createGroupTransform());
            group->appendTransform(config->getProcessor(scene->getName(), display, view,
                ocio::TRANSFORM_DIR_FORWARD)->createGroupTransform());
            return config->getProcessor(group)->getDefaultCPUProcessor();
        }
    }
    return config->getProcessor(source, display, view, ocio::TRANSFORM_DIR_FORWARD)
        ->getDefaultCPUProcessor();
}

static void convert(int argc, char **argv, const ocio::ConstConfigRcPtr &config) {
    if (argc != 11) throw std::runtime_error("Invalid stream arguments");
    const auto cpu = processor(config, argv[3], argv[4], argv[5], argv[6]);
    const long width = std::stol(argv[7]), height = std::stol(argv[8]);
    const int channels = std::stoi(argv[9]);
    const bool associated = std::string(argv[10]) == "associated";
    const auto pixels = static_cast<size_t>(width) * static_cast<size_t>(height);
    if (width <= 0 || height <= 0 || pixels > 134217728 || (channels != 3 && channels != 4))
        throw std::runtime_error("Unsupported image dimensions or channel count");
    std::vector<float> planes(pixels * channels);
    const auto bytes = planes.size() * sizeof(float);
#ifdef _WIN32
    _setmode(_fileno(stdin), _O_BINARY);
    _setmode(_fileno(stdout), _O_BINARY);
#endif
    float *g = planes.data(), *b = g + pixels, *r = b + pixels;
    float *alpha = channels == 4 ? r + pixels : nullptr;
    // Bound per-frame work so encoding and decoding retain CPU capacity.
    const auto workers = pixels < 512 * 512 ? 1u :
        std::min({8u, std::max(1u, std::thread::hardware_concurrency() / 2),
                  static_cast<unsigned>(height)});
    const auto apply_rows = [&](unsigned stripe) {
        const long start = height * stripe / workers;
        const long stop = height * (stripe + 1) / workers;
        const auto first = static_cast<size_t>(start) * width;
        const auto end = static_cast<size_t>(stop) * width;
        if (associated && alpha) {
            for (size_t i = first; i < end; ++i) {
                if (alpha[i] > 0) { r[i] /= alpha[i]; g[i] /= alpha[i]; b[i] /= alpha[i]; }
            }
        }
        ocio::PlanarImageDesc rgb(r + first, g + first, b + first, nullptr, width, stop - start);
        cpu->apply(rgb);
    };
    std::vector<std::future<void>> tasks;
    tasks.reserve(workers - 1);
    while (true) {
        size_t used = std::fread(planes.data(), 1, bytes, stdin);
        if (!used && std::feof(stdin)) break;
        if (used != bytes) throw std::runtime_error("Incomplete decoded frame");
        for (unsigned i = 1; i < workers; ++i)
            tasks.emplace_back(std::async(std::launch::async, apply_rows, i));
        apply_rows(0);
        for (auto &task : tasks) task.get();
        tasks.clear();
        if (std::fwrite(planes.data(), 1, bytes, stdout) != bytes)
            throw std::runtime_error("Encoder closed its input");
    }
    if (std::fflush(stdout) != 0) throw std::runtime_error("Could not finish output");
}

int main(int argc, char **argv) {
    try {
        if (argc < 3) throw std::runtime_error("Expected catalog or stream and an OCIO config");
        auto config = ocio::Config::CreateFromFile(argv[2]);
        if (std::string(argv[1]) == "catalog") catalog(config, argc > 3 ? argv[3] : nullptr);
        else if (std::string(argv[1]) == "stream") convert(argc, argv, config);
        else throw std::runtime_error("Unknown OCIO command");
        return 0;
    } catch (const std::exception &error) {
        std::cerr << "rr-ocio: " << error.what() << "\n";
        return 1;
    }
}
