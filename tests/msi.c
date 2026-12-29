#include <windows.h>
#include <msiquery.h>
#include <stdio.h>

#define CHECK(call) do { UINT rc = (call); if (rc) { fprintf(stderr, "MSI line %d returned %u\n", __LINE__, rc); return 1; } } while (0)

int main(void) {
    const char *tables[] = {
        "Property\tValue\ns72\tl0\nProperty\tProperty\n"
        "ProductName\tBoxers MSI Test\nProductVersion\t1.0.0\nManufacturer\tBoxers\nProductLanguage\t1033\n"
        "ProductCode\t{71405377-AACB-48D1-BDFC-289238BE0C88}\n",
        "Directory\tDirectory_Parent\tDefaultDir\ns72\tS72\tl255\nDirectory\tDirectory\n"
        "TARGETDIR\t\tSourceDir\nMARKER\tTARGETDIR\tBXMSI\n",
        "Component\tComponentId\tDirectory_\tAttributes\tCondition\tKeyPath\n"
        "s72\tS38\ts72\ti2\tS255\tS72\nComponent\tComponent\n"
        "Marker\t{00A0B9CA-66D0-469A-B72F-40527F7E40DB}\tMARKER\t0\t\t\n",
        "Feature\tFeature_Parent\tTitle\tDescription\tDisplay\tLevel\tDirectory_\tAttributes\n"
        "s38\tS38\tL64\tL255\tI2\ti2\tS72\ti2\nFeature\tFeature\nMain\t\tTest\t\t1\t1\t\t0\n",
        "Feature_\tComponent_\ns38\ts72\nFeatureComponents\tFeature_\tComponent_\nMain\tMarker\n",
        "Directory_\tComponent_\ns72\ts72\nCreateFolder\tDirectory_\tComponent_\nMARKER\tMarker\n",
        "Action\tCondition\tSequence\ns72\tS255\tI2\nInstallExecuteSequence\tAction\n"
        "CostInitialize\t\t800\nFileCost\t\t900\nCostFinalize\t\t1000\nInstallValidate\t\t1400\n"
        "InstallInitialize\t\t1500\nProcessComponents\t\t1600\nCreateFolders\t\t3700\nInstallFinalize\t\t6600\n",
    };
    MSIHANDLE db, summary;
    CHECK(MsiOpenDatabaseA("C:\\Boxers Test.msi", MSIDBOPEN_CREATE, &db));
    for (size_t i = 0; i < sizeof(tables) / sizeof(*tables); ++i) {
        FILE *file = fopen("C:\\test.idt", "wt");
        if (!file || fputs(tables[i], file) < 0 || fclose(file)) return 2;
        CHECK(MsiDatabaseImportA(db, "C:\\", "test.idt"));
    }
    CHECK(MsiGetSummaryInformationA(db, NULL, 4, &summary));
    CHECK(MsiSummaryInfoSetPropertyA(summary, PIDSI_TEMPLATE, VT_LPSTR, 0, NULL, "Intel;1033"));
    CHECK(MsiSummaryInfoSetPropertyA(summary, PIDSI_REVNUMBER, VT_LPSTR, 0, NULL, "{965302CB-0DE0-435E-B570-85EDCF38CCC4}"));
    CHECK(MsiSummaryInfoSetPropertyA(summary, PIDSI_PAGECOUNT, VT_I4, 200, NULL, NULL));
    CHECK(MsiSummaryInfoSetPropertyA(summary, PIDSI_WORDCOUNT, VT_I4, 0, NULL, NULL));
    CHECK(MsiSummaryInfoPersist(summary));
    CHECK(MsiCloseHandle(summary));
    CHECK(MsiDatabaseCommit(db));
    CHECK(MsiCloseHandle(db));
    return 0;
}
